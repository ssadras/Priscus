//! The daily cleanup job (architecture 8.8): retention, expired credentials, and cache rows
//! nothing refers to any more.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::named_params;
use serde_json::json;
use tracing::{error, info};

use crate::db::Db;
use crate::now;

const DAY_SECS: i64 = 86400;
/// 03:00 UTC, in seconds after midnight.
const RUN_AT_SECS: i64 = 3 * 3600;
const OUTBOX_KEPT_SECS: i64 = 30 * DAY_SECS;
/// Each batch is one write transaction, so the single writer is free again after a few
/// milliseconds even when a year of history expires at once.
const BATCH_ROWS: i64 = 500;

/// Rows deleted per kind of row.
pub type Deleted = BTreeMap<&'static str, usize>;

/// One kind of deletable row. `sql` deletes at most `:limit` rows, and refers to `:cutoff`
/// only when `cutoff` is set.
struct Cleanup {
    name: &'static str,
    sql: &'static str,
    cutoff: Option<i64>,
}

/// Runs at 03:00 UTC every day, forever.
pub async fn run(db: Arc<Db>, changes_retention: Duration) {
    let changes_retention_secs =
        i64::try_from(changes_retention.as_secs()).expect("retention fits in i64 seconds");
    loop {
        let wait = secs_until_next_run(now());
        tokio::time::sleep(Duration::from_secs(wait.unsigned_abs())).await;
        let started_at = now();
        let result = housekeep(&db, started_at, changes_retention_secs).await;
        match &result {
            Ok(deleted) => info!(?deleted, "housekeeping finished"),
            Err(error) => error!(%error, "housekeeping failed"),
        }
        if let Err(error) = record_run(&db, started_at, result).await {
            error!(%error, "recording the housekeeping run");
        }
    }
}

fn secs_until_next_run(now: i64) -> i64 {
    match (RUN_AT_SECS - now.rem_euclid(DAY_SECS)).rem_euclid(DAY_SECS) {
        0 => DAY_SECS,
        wait => wait,
    }
}

async fn record_run(
    db: &Arc<Db>,
    started_at: i64,
    result: anyhow::Result<Deleted>,
) -> anyhow::Result<()> {
    let status = json!({
        "started_at": started_at,
        "finished_at": now(),
        "deleted": result.as_ref().ok(),
        "error": result.as_ref().err().map(|error| format!("{error:#}")),
    })
    .to_string();
    db.write(move |conn| {
        conn.execute(
            "INSERT INTO server_state (key, value) VALUES ('housekeeping', :status)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            named_params! { ":status": status },
        )
    })
    .await?;
    Ok(())
}

/// Deletes what has expired or lost its referrers as of `now`, then lets SQLite refresh its
/// statistics. History older than `changes_retention_secs` goes.
pub async fn housekeep(
    db: &Arc<Db>,
    now: i64,
    changes_retention_secs: i64,
) -> anyhow::Result<Deleted> {
    let mut deleted = Deleted::new();
    for cleanup in cleanups(now, changes_retention_secs) {
        let mut total = 0;
        loop {
            let batch = delete_batch(db, &cleanup).await?;
            total += batch;
            if batch < BATCH_ROWS as usize {
                break;
            }
            // Gives a waiting request the writer between two batches.
            tokio::task::yield_now().await;
        }
        deleted.insert(cleanup.name, total);
    }
    db.write(|conn| conn.execute_batch("PRAGMA optimize"))
        .await?;
    Ok(deleted)
}

async fn delete_batch(db: &Arc<Db>, cleanup: &Cleanup) -> anyhow::Result<usize> {
    let (sql, cutoff) = (cleanup.sql, cleanup.cutoff);
    let deleted = db
        .write(move |conn| match cutoff {
            Some(cutoff) => conn
                .prepare_cached(sql)?
                .execute(named_params! { ":cutoff": cutoff, ":limit": BATCH_ROWS }),
            None => conn
                .prepare_cached(sql)?
                .execute(named_params! { ":limit": BATCH_ROWS }),
        })
        .await?;
    Ok(deleted)
}

/// In dependency order: a package row can only go after the upstream row and the history that
/// named it.
fn cleanups(now: i64, changes_retention_secs: i64) -> [Cleanup; 7] {
    [
        Cleanup {
            name: "changes",
            sql: "DELETE FROM changes
                  WHERE id IN (SELECT id FROM changes WHERE at < :cutoff LIMIT :limit)",
            cutoff: Some(now - changes_retention_secs),
        },
        Cleanup {
            name: "sessions",
            sql: "DELETE FROM sessions
                  WHERE token_hash IN (
                    SELECT token_hash FROM sessions WHERE expires_at < :cutoff LIMIT :limit
                  )",
            cutoff: Some(now),
        },
        Cleanup {
            name: "invite_and_reset_links",
            sql: "DELETE FROM user_tokens
                  WHERE id IN (
                    SELECT id FROM user_tokens
                    WHERE purpose IN ('invite', 'reset') AND expires_at < :cutoff
                    LIMIT :limit
                  )",
            cutoff: Some(now),
        },
        // Unsent mail is given up a day after queuing, so by the cutoff it is only a record.
        Cleanup {
            name: "old_outbox",
            sql: "DELETE FROM outbox
                  WHERE id IN (
                    SELECT id FROM outbox WHERE coalesce(sent_at, created_at) < :cutoff LIMIT :limit
                  )",
            cutoff: Some(now - OUTBOX_KEPT_SECS),
        },
        // Entries are only wanted for sources that have no candidate on any row. A name that no
        // such source of the ecosystem installs is dead weight, and the resolver refetches the
        // index if the name ever comes back.
        Cleanup {
            name: "repo_index_entries",
            sql: "DELETE FROM repo_index_entries
                  WHERE (index_id, name) IN (
                    SELECT e.index_id, e.name
                    FROM repo_index_entries e
                    JOIN repo_indexes x ON x.id = e.index_id
                    WHERE NOT EXISTS (
                      SELECT 1
                      FROM packages p
                      JOIN installed i ON i.package_id = p.id
                      JOIN sources s ON s.id = i.source_id
                      WHERE p.ecosystem = x.ecosystem AND p.name = e.name
                        AND NOT EXISTS (
                          SELECT 1 FROM installed c
                          WHERE c.source_id = s.id AND c.candidate IS NOT NULL
                        )
                    )
                    LIMIT :limit
                  )",
            cutoff: None,
        },
        Cleanup {
            name: "upstream",
            sql: "DELETE FROM upstream
                  WHERE package_id IN (
                    SELECT u.package_id FROM upstream u
                    WHERE NOT EXISTS (SELECT 1 FROM installed i WHERE i.package_id = u.package_id)
                    LIMIT :limit
                  )",
            cutoff: None,
        },
        Cleanup {
            name: "packages",
            sql: "DELETE FROM packages
                  WHERE id IN (
                    SELECT p.id FROM packages p
                    WHERE NOT EXISTS (SELECT 1 FROM installed i WHERE i.package_id = p.id)
                      AND NOT EXISTS (SELECT 1 FROM changes c WHERE c.package_id = p.id)
                    LIMIT :limit
                  )",
            cutoff: None,
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_run_is_the_coming_03_00_utc() {
        let day = 20_000 * DAY_SECS;
        let cases = [
            (day, 3 * 3600),
            (day + 3 * 3600 - 1, 1),
            (day + 3 * 3600, DAY_SECS),
            (day + 3 * 3600 + 1, DAY_SECS - 1),
            (day + 23 * 3600, 4 * 3600),
        ];
        for (now, want) in cases {
            assert_eq!(secs_until_next_run(now), want, "now = {}", now - day);
        }
    }
}
