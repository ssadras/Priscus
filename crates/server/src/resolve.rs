use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, named_params};
use serde_json::json;
use tokio::sync::{Notify, Semaphore, SemaphorePermit};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{error, info, warn};

use crate::config::{Config, RegistryLimit};
use crate::db::Db;
use crate::drift::{self, Scope};
use crate::ecosystem;
use crate::ecosystem::upstream::{Fetch, FetchError, Fetched, Http, Upstream};
use crate::now;

const BATCH_SIZE: usize = 50;
const FIRST_RETRY_SECS: i64 = 15 * 60;

/// Requests per second as a minimum spacing between request starts, and a cap on requests in
/// flight. A bucket that never holds more than one token is enough here, and it can't burst.
struct Limiter {
    spacing: Duration,
    next_start: Mutex<Instant>,
    in_flight: Semaphore,
}

impl Limiter {
    fn new(limit: RegistryLimit) -> Limiter {
        Limiter {
            spacing: Duration::from_secs(1) / limit.rps,
            next_start: Mutex::new(Instant::now()),
            in_flight: Semaphore::new(limit.concurrency as usize),
        }
    }

    async fn acquire(&self) -> SemaphorePermit<'_> {
        let permit = self
            .in_flight
            .acquire()
            .await
            .expect("the semaphore is never closed");
        let start = {
            let mut next_start = self.next_start.lock().expect("limiter mutex poisoned");
            let start = (*next_start).max(Instant::now());
            *next_start = start + self.spacing;
            start
        };
        tokio::time::sleep_until(start).await;
        permit
    }
}

#[derive(Clone)]
struct Due {
    package_id: i64,
    ecosystem: &'static str,
    name: String,
    fetch: Fetch,
    etag: Option<String>,
    failures: i64,
}

pub struct Resolver {
    db: Arc<Db>,
    http: Arc<Http>,
    limiters: HashMap<&'static str, Arc<Limiter>>,
    interval: Duration,
    cache_ttl_secs: i64,
}

impl Resolver {
    pub fn new(db: Arc<Db>, config: &Config, http: Http) -> Resolver {
        let limiters = ecosystem::ecosystems()
            .iter()
            .filter_map(|ecosystem| {
                let Upstream::Registry { limit, .. } = ecosystem.upstream() else {
                    return None;
                };
                let limit = config
                    .resolver
                    .limits
                    .get(ecosystem.id())
                    .copied()
                    .unwrap_or(limit);
                Some((ecosystem.id(), Arc::new(Limiter::new(limit))))
            })
            .collect();
        Resolver {
            db,
            http: Arc::new(http),
            limiters,
            interval: config.resolver.interval,
            cache_ttl_secs: i64::try_from(config.resolver.cache_ttl.as_secs())
                .expect("cache_ttl fits in i64 seconds"),
        }
    }

    /// Resolves every due package, then waits for the interval or for `wake`, forever.
    pub async fn run(self, wake: Arc<Notify>) {
        loop {
            match self.cycle(now()).await {
                Ok((checked, errors)) => info!(checked, errors, "resolver cycle finished"),
                Err(error) => error!(%error, "resolver cycle failed"),
            }
            tokio::select! {
                () = tokio::time::sleep(self.interval) => {}
                () = wake.notified() => {}
            }
        }
    }

    /// One pass over the packages due at `now`. Returns how many were checked and how many failed.
    pub async fn cycle(&self, now: i64) -> anyhow::Result<(usize, usize)> {
        let due = self.db.read(move |conn| due_packages(conn, now)).await?;
        let mut errors = 0;
        for batch in due.chunks(BATCH_SIZE) {
            errors += self.resolve_batch(batch, now).await?;
        }
        let status = json!({
            "started_at": now,
            "finished_at": crate::now(),
            "checked": due.len(),
            "errors": errors,
        })
        .to_string();
        self.db
            .write(move |conn| {
                conn.execute(
                    "INSERT INTO server_state (key, value) VALUES ('resolver', :status)
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    named_params! { ":status": status },
                )
            })
            .await?;
        Ok((due.len(), errors))
    }

    async fn resolve_batch(&self, batch: &[Due], now: i64) -> anyhow::Result<usize> {
        let mut fetches = JoinSet::new();
        for due in batch {
            let due = due.clone();
            let http = self.http.clone();
            let limiter = self.limiters[due.ecosystem].clone();
            fetches.spawn(async move {
                let _permit = limiter.acquire().await;
                let result = (due.fetch)(&http, &due.name, due.etag.as_deref()).await;
                (due, result)
            });
        }
        let mut answers = Vec::with_capacity(batch.len());
        while let Some(answer) = fetches.join_next().await {
            answers.push(answer?);
        }
        let errors = answers.iter().filter(|(_, result)| result.is_err()).count();
        let cache_ttl_secs = self.cache_ttl_secs;
        self.db
            .write(move |conn| {
                for (due, result) in &answers {
                    store(conn, due, result, now, cache_ttl_secs)?;
                }
                let package_ids = answers.iter().map(|(due, _)| due.package_id).collect();
                drift::recompute(conn, Scope::Packages(package_ids), now)
            })
            .await?;
        Ok(errors)
    }
}

/// Packages that installed rows refer to and whose registry answer is missing or expired,
/// never-checked ones first.
fn due_packages(conn: &Connection, now: i64) -> rusqlite::Result<Vec<Due>> {
    let mut select = conn.prepare_cached(
        "SELECT p.id, p.ecosystem, p.name, u.etag, COALESCE(u.failures, 0)
         FROM packages p
         LEFT JOIN upstream u ON u.package_id = p.id
         WHERE EXISTS (SELECT 1 FROM installed i WHERE i.package_id = p.id)
           AND (u.package_id IS NULL OR u.next_check_at <= :now)
         ORDER BY u.package_id IS NOT NULL, u.next_check_at, p.id",
    )?;
    let rows = select.query_map(named_params! { ":now": now }, |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, i64>(4)?,
        ))
    })?;
    let mut due = Vec::new();
    for row in rows {
        let (package_id, ecosystem, name, etag, failures) = row?;
        let Some(ecosystem) = ecosystem::find(&ecosystem) else {
            continue;
        };
        let Upstream::Registry { fetch, .. } = ecosystem.upstream() else {
            continue;
        };
        due.push(Due {
            package_id,
            ecosystem: ecosystem.id(),
            name,
            fetch,
            etag,
            failures,
        });
    }
    Ok(due)
}

fn store(
    conn: &Connection,
    due: &Due,
    result: &Result<Fetched, FetchError>,
    now: i64,
    cache_ttl_secs: i64,
) -> rusqlite::Result<()> {
    let next_check_at = now + cache_ttl_secs;
    match result {
        Ok(Fetched::NotModified) => {
            conn.prepare_cached(
                "UPDATE upstream
                 SET status = 'ok', error = NULL, ok_at = :now, checked_at = :now,
                     next_check_at = :next_check_at, failures = 0
                 WHERE package_id = :package",
            )?
            .execute(named_params! {
                ":package": due.package_id, ":now": now, ":next_check_at": next_check_at,
            })?;
        }
        Ok(answer) => {
            let (status, releases, latest_tag, etag) = match answer {
                Fetched::Found {
                    releases,
                    latest_tag,
                    etag,
                } => (
                    "ok",
                    Some(serde_json::to_string(releases).expect("releases serialize")),
                    latest_tag,
                    etag,
                ),
                _ => ("not_found", None, &None, &None),
            };
            conn.prepare_cached(
                "INSERT OR REPLACE INTO upstream
                    (package_id, status, releases, latest_tag, etag, ok_at, checked_at, next_check_at)
                 VALUES (:package, :status, :releases, :latest_tag, :etag, :now, :now, :next_check_at)",
            )?
            .execute(named_params! {
                ":package": due.package_id, ":status": status, ":releases": releases,
                ":latest_tag": latest_tag, ":etag": etag, ":now": now,
                ":next_check_at": next_check_at,
            })?;
        }
        Err(error) => {
            warn!(package = %due.name, ecosystem = due.ecosystem, error = %error.message, "registry lookup failed");
            // Keeps the previous releases and etag (L8), and retries sooner than a fresh answer would.
            let retry_in = FIRST_RETRY_SECS
                .saturating_mul(1 << due.failures.min(20))
                .min(cache_ttl_secs);
            conn.prepare_cached(
                "INSERT INTO upstream (package_id, status, error, checked_at, next_check_at, failures)
                 VALUES (:package, 'error', :error, :now, :next_check_at, :failures)
                 ON CONFLICT (package_id) DO UPDATE SET
                    status = 'error', error = excluded.error, checked_at = excluded.checked_at,
                    next_check_at = excluded.next_check_at, failures = excluded.failures",
            )?
            .execute(named_params! {
                ":package": due.package_id, ":error": error.message, ":now": now,
                ":next_check_at": now + retry_in, ":failures": due.failures + 1,
            })?;
        }
    }
    Ok(())
}
