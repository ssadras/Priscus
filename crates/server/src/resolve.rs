use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, named_params};
use serde_json::json;
use tokio::sync::{Notify, Semaphore, SemaphorePermit};
use tokio::task::JoinSet;
use tokio::time::Instant;
use tracing::{error, info, warn};

use crate::config::{Config, RegistryLimit};
use crate::db::Db;
use crate::drift::{self, Scope};
use crate::ecosystem;
use crate::ecosystem::upstream::{
    Fetch, FetchError, FetchIndex, Fetched, Http, IndexFetched, Upstream,
};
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
            .map(|ecosystem| {
                let (Upstream::Registry { limit, .. } | Upstream::RepoIndex { limit, .. }) =
                    ecosystem.upstream();
                let limit = config
                    .resolver
                    .limits
                    .get(ecosystem.id())
                    .copied()
                    .unwrap_or(limit);
                (ecosystem.id(), Arc::new(Limiter::new(limit)))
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
        let (indexes_checked, index_errors) = self.refresh_indexes(now).await?;
        let (checked, errors) = (due.len() + indexes_checked, errors + index_errors);
        let status = json!({
            "started_at": now,
            "finished_at": crate::now(),
            "checked": checked,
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
        Ok((checked, errors))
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

    /// Fetches the package indexes that are missing, expired or lack a package a source now
    /// asks about. Returns how many were checked and how many failed.
    async fn refresh_indexes(&self, now: i64) -> anyhow::Result<(usize, usize)> {
        let due = self.db.read(move |conn| due_indexes(conn, now)).await?;
        let mut fetches = JoinSet::new();
        for index in due {
            let http = self.http.clone();
            let limiter = self.limiters[index.ecosystem].clone();
            fetches.spawn(async move {
                let _permit = limiter.acquire().await;
                let result =
                    (index.fetch_index)(&http, &index.url, index.etag.as_deref(), &index.wanted)
                        .await;
                (index, result)
            });
        }
        let mut answers = Vec::with_capacity(fetches.len());
        while let Some(answer) = fetches.join_next().await {
            answers.push(answer?);
        }
        let errors = answers.iter().filter(|(_, result)| result.is_err()).count();
        let checked = answers.len();
        let cache_ttl_secs = self.cache_ttl_secs;
        self.db
            .write(move |conn| {
                let mut package_ids = BTreeSet::new();
                for (index, result) in &answers {
                    store_index(conn, index, result, now, cache_ttl_secs)?;
                    if matches!(
                        result,
                        Ok(IndexFetched::Found { .. } | IndexFetched::NotFound)
                    ) {
                        package_ids.extend(package_ids_of(conn, index)?);
                    }
                }
                drift::recompute(
                    conn,
                    Scope::Packages(package_ids.into_iter().collect()),
                    now,
                )
            })
            .await?;
        Ok((checked, errors))
    }
}

/// A package index to fetch, with the package names the sources that use it ask about.
struct DueIndex {
    ecosystem: &'static str,
    url: String,
    fetch_index: FetchIndex,
    wanted: HashSet<String>,
    etag: Option<String>,
    failures: i64,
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
            let retry_in = retry_delay_secs(due.failures, cache_ttl_secs);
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

fn retry_delay_secs(failures: i64, cache_ttl_secs: i64) -> i64 {
    FIRST_RETRY_SECS
        .saturating_mul(1 << failures.min(20))
        .min(cache_ttl_secs)
}

/// The indexes that sources without candidates need, which are missing, expired, or do not
/// yet cover every package those sources ask about. A source with a candidate on any row
/// has an apt policy behind it and needs no index.
fn due_indexes(conn: &Connection, now: i64) -> rusqlite::Result<Vec<DueIndex>> {
    let mut select_sources = conn.prepare_cached(
        "SELECT s.id, s.ecosystem, s.channel, h.arch
         FROM sources s
         JOIN hosts h ON h.id = s.host_id
         WHERE s.channel IS NOT NULL AND h.arch IS NOT NULL
           AND NOT EXISTS (
             SELECT 1 FROM installed i WHERE i.source_id = s.id AND i.candidate IS NOT NULL
           )",
    )?;
    let sources = select_sources
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut select_names = conn.prepare_cached(
        "SELECT DISTINCT p.name
         FROM installed i JOIN packages p ON p.id = i.package_id
         WHERE i.source_id = :source",
    )?;
    // Sorted by URL, so the cycle fetches in a steady order.
    let mut wanted: BTreeMap<String, (&'static dyn ecosystem::Ecosystem, HashSet<String>)> =
        BTreeMap::new();
    for (source_id, ecosystem, channel, arch) in sources {
        let Some(ecosystem) = ecosystem::find(&ecosystem) else {
            continue;
        };
        let urls = ecosystem
            .upstream()
            .index_urls(&channel, &arch)
            .map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    2,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
        if urls.is_empty() {
            continue;
        }
        let names = select_names
            .query_map(named_params! { ":source": source_id }, |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for url in urls {
            let (_, wanted_names) = wanted
                .entry(url)
                .or_insert_with(|| (ecosystem, HashSet::new()));
            wanted_names.extend(names.iter().cloned());
        }
    }

    let mut select_stored = conn.prepare_cached(
        "SELECT id, etag, next_check_at, failures FROM repo_indexes WHERE url = :url",
    )?;
    let mut select_covered =
        conn.prepare_cached("SELECT name FROM repo_index_entries WHERE index_id = :index")?;
    let mut due = Vec::new();
    for (url, (ecosystem, wanted)) in wanted {
        let Upstream::RepoIndex { fetch_index, .. } = ecosystem.upstream() else {
            continue;
        };
        let stored = select_stored
            .query_row(named_params! { ":url": url }, |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            })
            .optional()?;
        let (etag, failures, is_due) = match stored {
            None => (None, 0, true),
            Some((index_id, etag, next_check_at, failures)) => {
                let covered = select_covered
                    .query_map(named_params! { ":index": index_id }, |row| {
                        row.get::<_, String>(0)
                    })?
                    .collect::<rusqlite::Result<HashSet<_>>>()?;
                let is_covered = wanted.is_subset(&covered);
                // A failing index waits out its backoff even when it lacks names.
                let is_due = next_check_at <= now || (!is_covered && failures == 0);
                // The stored answer says nothing about names it was not asked for.
                (etag.filter(|_| is_covered), failures, is_due)
            }
        };
        if is_due {
            due.push(DueIndex {
                ecosystem: ecosystem.id(),
                url,
                fetch_index,
                wanted,
                etag,
                failures,
            });
        }
    }
    Ok(due)
}

fn store_index(
    conn: &Connection,
    index: &DueIndex,
    result: &Result<IndexFetched, FetchError>,
    now: i64,
    cache_ttl_secs: i64,
) -> rusqlite::Result<()> {
    let next_check_at = now + cache_ttl_secs;
    match result {
        Ok(IndexFetched::NotModified) => {
            conn.prepare_cached(
                "UPDATE repo_indexes
                 SET status = 'ok', error = NULL, fetched_at = :now, next_check_at = :next_check_at,
                     failures = 0
                 WHERE url = :url",
            )?
            .execute(named_params! {
                ":url": index.url, ":now": now, ":next_check_at": next_check_at,
            })?;
        }
        Ok(answer) => {
            let (status, latest, etag) = match answer {
                IndexFetched::Found { latest, etag } => ("ok", Some(latest), etag),
                _ => ("not_found", None, &None),
            };
            let index_id: i64 = conn
                .prepare_cached(
                    "INSERT INTO repo_indexes
                        (ecosystem, url, status, etag, fetched_at, next_check_at)
                     VALUES (:ecosystem, :url, :status, :etag, :now, :next_check_at)
                     ON CONFLICT (url) DO UPDATE SET
                        status = excluded.status, error = NULL, etag = excluded.etag,
                        fetched_at = excluded.fetched_at, next_check_at = excluded.next_check_at,
                        failures = 0
                     RETURNING id",
                )?
                .query_row(
                    named_params! {
                        ":ecosystem": index.ecosystem, ":url": index.url, ":status": status,
                        ":etag": etag, ":now": now, ":next_check_at": next_check_at,
                    },
                    |row| row.get(0),
                )?;
            conn.prepare_cached("DELETE FROM repo_index_entries WHERE index_id = :index")?
                .execute(named_params! { ":index": index_id })?;
            let mut insert = conn.prepare_cached(
                "INSERT INTO repo_index_entries (index_id, name, version)
                 VALUES (:index, :name, :version)",
            )?;
            for name in &index.wanted {
                let version = latest.and_then(|latest| latest.get(name));
                insert.execute(named_params! {
                    ":index": index_id, ":name": name, ":version": version,
                })?;
            }
        }
        Err(error) => {
            warn!(url = %index.url, ecosystem = index.ecosystem, error = %error.message, "package index fetch failed");
            // Keeps the previous entries and etag, like a failing registry (L8).
            let retry_in = retry_delay_secs(index.failures, cache_ttl_secs);
            conn.prepare_cached(
                "INSERT INTO repo_indexes (ecosystem, url, status, error, next_check_at, failures)
                 VALUES (:ecosystem, :url, 'error', :error, :next_check_at, :failures)
                 ON CONFLICT (url) DO UPDATE SET
                    status = 'error', error = excluded.error,
                    next_check_at = excluded.next_check_at, failures = excluded.failures",
            )?
            .execute(named_params! {
                ":ecosystem": index.ecosystem, ":url": index.url, ":error": error.message,
                ":next_check_at": now + retry_in, ":failures": index.failures + 1,
            })?;
        }
    }
    Ok(())
}

fn package_ids_of(conn: &Connection, index: &DueIndex) -> rusqlite::Result<Vec<i64>> {
    let mut select = conn
        .prepare_cached("SELECT id FROM packages WHERE ecosystem = :ecosystem AND name = :name")?;
    index
        .wanted
        .iter()
        .map(|name| {
            select.query_row(
                named_params! { ":ecosystem": index.ecosystem, ":name": name },
                |row| row.get(0),
            )
        })
        .collect()
}
