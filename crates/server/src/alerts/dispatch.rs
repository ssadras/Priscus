//! Turning pending alert items into queued emails (architecture 8.7 "Delivery").

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, named_params};
use tracing::{error, info};

use super::matching::{Gap, open_gaps};
use super::render::render;
use super::schedule::{next_digest, time_zone};
use super::{AlertRule, Timing, match_stale};
use crate::config::Config;
use crate::db::Db;

/// Immediate alerts wait this long after the oldest pending item, so one report that opens forty
/// gaps sends one email.
const COALESCE_SECS: i64 = 60;
const STALE_CHECK_EVERY_SECS: i64 = 15 * 60;
const TICK: Duration = Duration::from_secs(60);

pub fn stale_before(config: &Config, now: i64) -> i64 {
    now - i64::try_from(config.hosts.stale_after.as_secs()).unwrap_or(i64::MAX)
}

/// Queues the emails that are due at `now` and returns how many. Pending items that are no
/// longer open or no longer visible to the rule's owner are dropped without a word.
pub fn dispatch(conn: &Connection, now: i64, config: &Config) -> rusqlite::Result<usize> {
    let mut queued = 0;
    for rule in AlertRule::load_all(conn)? {
        let pending = pending_items(conn, rule.id)?;
        let zone = time_zone(&rule.owner_time_zone);
        let due = match rule.timing {
            Timing::Immediate => pending
                .iter()
                .map(|(_, matched_at)| *matched_at)
                .min()
                .is_some_and(|oldest| oldest <= now - COALESCE_SECS),
            Timing::Daily | Timing::Weekly => match rule.next_send_at {
                Some(at) => at <= now,
                None => {
                    set_next_send(
                        conn,
                        &rule,
                        next_digest(now, rule.timing, &zone, &config.digest),
                    )?;
                    false
                }
            },
        };
        if !due {
            continue;
        }
        if rule.timing != Timing::Immediate {
            set_next_send(
                conn,
                &rule,
                next_digest(now, rule.timing, &zone, &config.digest),
            )?;
        }
        if rule.is_muted(now) || pending.is_empty() {
            continue;
        }

        let mut open: HashMap<String, Gap> = open_gaps(conn, &rule, stale_before(config, now))?
            .into_iter()
            .map(|gap| (gap.key.clone(), gap))
            .collect();
        let mut kept = Vec::new();
        for (key, _) in &pending {
            match open.remove(key) {
                Some(gap) => kept.push(gap),
                None => drop_item(conn, rule.id, key)?,
            }
        }
        if kept.is_empty() {
            continue;
        }
        let mail = match render(&rule, &kept, &config.public_url, &zone) {
            Ok(mail) => mail,
            Err(error) => {
                error!(rule = rule.id, %error, "rendering alert email");
                continue;
            }
        };
        conn.execute(
            "INSERT INTO outbox (channel, recipient, subject, body_text, body_html, created_at,
                                 next_attempt_at)
             VALUES ('email', :to, :subject, :text, :html, :now, :now)",
            named_params! {
                ":to": rule.owner_email,
                ":subject": mail.subject,
                ":text": mail.text,
                ":html": mail.html,
                ":now": now,
            },
        )?;
        for gap in &kept {
            conn.execute(
                "UPDATE alert_items SET sent_at = :now WHERE rule_id = :rule AND gap_key = :key",
                named_params! { ":now": now, ":rule": rule.id, ":key": gap.key },
            )?;
        }
        queued += 1;
    }
    Ok(queued)
}

/// `(gap_key, matched_at)` of the items the rule has not sent.
fn pending_items(conn: &Connection, rule_id: i64) -> rusqlite::Result<Vec<(String, i64)>> {
    conn.prepare_cached(
        "SELECT gap_key, matched_at
         FROM alert_items
         WHERE rule_id = :rule AND sent_at IS NULL AND suppressed = 0
         ORDER BY matched_at, gap_key",
    )?
    .query_map(named_params! { ":rule": rule_id }, |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?
    .collect()
}

fn drop_item(conn: &Connection, rule_id: i64, key: &str) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE alert_items SET suppressed = 1 WHERE rule_id = :rule AND gap_key = :key",
        named_params! { ":rule": rule_id, ":key": key },
    )?;
    Ok(())
}

fn set_next_send(conn: &Connection, rule: &AlertRule, at: Option<i64>) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE alert_rules SET next_send_at = :at WHERE id = :id",
        named_params! { ":at": at, ":id": rule.id },
    )?;
    Ok(())
}

/// The alert-dispatch (every minute) and stale-check (every 15 minutes) jobs.
pub async fn run(db: Arc<Db>, config: Arc<Config>) {
    let mut ticks = tokio::time::interval(TICK);
    let mut next_stale_check = 0;
    loop {
        ticks.tick().await;
        let now = crate::now();
        let stale_check_due = now >= next_stale_check;
        if stale_check_due {
            next_stale_check = now + STALE_CHECK_EVERY_SECS;
        }
        let config = config.clone();
        let result = db
            .write(move |conn| {
                if stale_check_due {
                    match_stale(conn, stale_before(&config, now), now)?;
                }
                dispatch(conn, now, &config)
            })
            .await;
        match result {
            Ok(0) => {}
            Ok(queued) => info!(queued, "alert emails queued"),
            Err(error) => error!(error = format!("{error:#}"), "dispatching alerts"),
        }
    }
}
