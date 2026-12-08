//! Delivery: the `Channel` seam, the SMTP channel and the outbox worker (architecture 8.7).

mod smtp;

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::named_params;
use tracing::{error, info, warn};

pub use smtp::SmtpChannel;

use crate::config::Config;
use crate::db::Db;

/// Failures retry after 1 minute, doubling up to 6 hours, and stop 24 hours after queuing.
const FIRST_RETRY_SECS: i64 = 60;
const LONGEST_RETRY_SECS: i64 = 6 * 3600;
pub(crate) const GIVE_UP_AFTER_SECS: i64 = 24 * 3600;
const TICK: Duration = Duration::from_secs(60);
const BATCH: i64 = 50;

pub struct Message {
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
}

#[derive(Debug)]
pub struct SendError(pub String);

impl fmt::Display for SendError {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        out.write_str(&self.0)
    }
}

impl std::error::Error for SendError {}

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One way to deliver a message to a person. `outbox.channel` names the implementation.
pub trait Channel: Send + Sync {
    fn id(&self) -> &'static str;
    fn send<'a>(
        &'a self,
        to: &'a str,
        message: &'a Message,
    ) -> BoxFuture<'a, Result<(), SendError>>;
}

/// The channels the configuration enables. Email needs `[smtp]`.
pub fn channels(config: &Config) -> anyhow::Result<Vec<Box<dyn Channel>>> {
    let mut channels: Vec<Box<dyn Channel>> = Vec::new();
    if let Some(smtp) = &config.smtp {
        channels.push(Box::new(SmtpChannel::new(smtp)?));
    }
    Ok(channels)
}

/// Seconds to wait after the `attempts`-th failed attempt.
fn backoff_secs(attempts: u32) -> i64 {
    FIRST_RETRY_SECS
        .saturating_mul(1 << attempts.saturating_sub(1).min(20))
        .min(LONGEST_RETRY_SECS)
}

struct Queued {
    id: i64,
    channel: String,
    recipient: String,
    message: Message,
    attempts: u32,
}

/// Sends every queued message that is due at `now`; returns how many were delivered.
pub async fn drain(db: &Arc<Db>, channels: &[Box<dyn Channel>], now: i64) -> anyhow::Result<usize> {
    let due = db
        .read(move |conn| {
            conn.prepare(
                "SELECT id, channel, recipient, subject, body_text, body_html, attempts
                 FROM outbox
                 WHERE sent_at IS NULL
                   AND next_attempt_at <= :now
                   AND created_at + :give_up > :now
                 ORDER BY id
                 LIMIT :batch",
            )?
            .query_map(
                named_params! { ":now": now, ":give_up": GIVE_UP_AFTER_SECS, ":batch": BATCH },
                |row| {
                    Ok(Queued {
                        id: row.get(0)?,
                        channel: row.get(1)?,
                        recipient: row.get(2)?,
                        message: Message {
                            subject: row.get(3)?,
                            text: row.get(4)?,
                            html: row.get(5)?,
                        },
                        attempts: row.get(6)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .await?;

    let mut delivered = 0;
    for queued in due {
        let outcome = match channels
            .iter()
            .find(|channel| channel.id() == queued.channel)
        {
            Some(channel) => channel.send(&queued.recipient, &queued.message).await,
            None => Err(SendError(format!(
                "the {} channel is not configured",
                queued.channel
            ))),
        };
        let attempts = queued.attempts + 1;
        let (id, error) = (queued.id, outcome.err().map(|error| error.to_string()));
        if let Some(error) = &error {
            warn!(outbox = id, attempts, %error, "sending queued mail failed");
        } else {
            delivered += 1;
        }
        db.write(move |conn| {
            conn.execute(
                "UPDATE outbox
                 SET attempts = :attempts,
                     error = :error,
                     sent_at = CASE WHEN :error IS NULL THEN :now END,
                     next_attempt_at = :now + :backoff
                 WHERE id = :id",
                named_params! {
                    ":attempts": attempts,
                    ":error": error,
                    ":now": now,
                    ":backoff": backoff_secs(attempts),
                    ":id": id,
                },
            )
        })
        .await?;
    }
    Ok(delivered)
}

/// The outbox job, every minute.
pub async fn run(db: Arc<Db>, channels: Vec<Box<dyn Channel>>) {
    let mut ticks = tokio::time::interval(TICK);
    loop {
        ticks.tick().await;
        match drain(&db, &channels, crate::now()).await {
            Ok(0) => {}
            Ok(delivered) => info!(delivered, "queued mail sent"),
            Err(error) => error!(error = format!("{error:#}"), "draining the outbox"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_double_up_to_six_hours() {
        let cases = [
            (1, 60),
            (2, 120),
            (3, 240),
            (8, 7680),
            (9, 15360),
            (10, 21600),
            (40, 21600),
        ];
        for (attempts, want) in cases {
            assert_eq!(backoff_secs(attempts), want, "after {attempts} attempts");
        }
    }
}
