use std::sync::Arc;

use priscus_server::db::Db;
use priscus_server::housekeeping::housekeep;

const NOW: i64 = 100_000_000;
const DAY: i64 = 86400;
const RETENTION_SECS: i64 = 365 * DAY;

fn count(conn: &rusqlite::Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |row| row.get(0)).unwrap()
}

async fn count_in(db: &Arc<Db>, sql: &'static str) -> i64 {
    db.read(move |conn| Ok(count(conn, sql))).await.unwrap()
}

/// One host with two deb sources: `plain` has no candidates, `with_candidates` has some.
/// Packages: curl (installed on `plain`), bash (installed on `with_candidates`), zzz and
/// old (installed nowhere, `old` only in expired history).
async fn seed(db: &Arc<Db>) {
    db.write(|conn| {
        conn.execute_batch(&format!(
            "INSERT INTO users (id, email, name, created_at) VALUES (1, 'a@example.com', 'A', 1);
             INSERT INTO hosts (id, name, access, created_at) VALUES (1, 'web', 'public', 1);
             INSERT INTO sources (id, host_id, kind, ecosystem, location, read_from, first_seen_at, last_seen_at)
               VALUES (1, 1, 'container', 'deb', 'plain', 'x', 1, 1),
                      (2, 1, 'container', 'deb', 'with_candidates', 'x', 1, 1);
             INSERT INTO packages (id, ecosystem, name)
               VALUES (1, 'deb', 'curl'), (2, 'deb', 'bash'), (3, 'deb', 'zzz'), (4, 'deb', 'old');
             INSERT INTO installed (source_id, package_id, version, candidate, first_seen_at)
               VALUES (1, 1, '1', NULL, 1), (2, 2, '1', '2', 1);
             INSERT INTO upstream (package_id, status, checked_at, next_check_at)
               VALUES (1, 'ok', 1, 1), (2, 'ok', 1, 1), (3, 'ok', 1, 1), (4, 'ok', 1, 1);
             INSERT INTO repo_indexes (id, ecosystem, url, status, next_check_at)
               VALUES (1, 'deb', 'http://mirror/Packages.gz', 'ok', 1);
             INSERT INTO repo_index_entries (index_id, name, version)
               VALUES (1, 'curl', '2'), (1, 'bash', '2'), (1, 'zzz', NULL);
             INSERT INTO changes (host_id, at, source_label, ecosystem, package_id, kind)
               VALUES (1, {old}, 's', 'deb', 4, 'added'), (1, {recent}, 's', 'deb', 1, 'added');
             INSERT INTO sessions (token_hash, user_id, created_at, expires_at)
               VALUES (x'01', 1, 1, {expired}), (x'02', 1, 1, {live});
             INSERT INTO user_tokens (user_id, purpose, token_hash, created_at, expires_at)
               VALUES (1, 'invite', x'01', 1, {expired}), (1, 'reset', x'02', 1, {live}),
                      (1, 'api', x'03', 1, {expired}), (1, 'api', x'04', 1, NULL);
             INSERT INTO outbox (channel, recipient, subject, body_text, created_at, next_attempt_at, sent_at)
               VALUES ('email', 'a', 's', 'b', 1, 1, {long_ago}), ('email', 'a', 's', 'b', 1, 1, {recent}),
                      ('email', 'a', 's', 'b', {recent}, 1, NULL),
                      ('email', 'a', 's', 'b', {long_ago}, 1, NULL);",
            old = NOW - RETENTION_SECS - 1,
            recent = NOW - 10,
            expired = NOW - 1,
            live = NOW + 100,
            long_ago = NOW - 31 * DAY,
        ))
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn housekeeping_deletes_what_expired_and_keeps_the_rest() {
    let db = Db::open_memory().unwrap();
    seed(&db).await;

    let deleted = housekeep(&db, NOW, RETENTION_SECS).await.unwrap();

    let want = [
        ("changes", 1),
        ("sessions", 1),
        ("invite_and_reset_links", 1),
        ("old_outbox", 2),
        ("repo_index_entries", 2),
        ("upstream", 2),
        ("packages", 2),
    ];
    for (kind, rows) in want {
        assert_eq!(deleted[kind], rows, "{kind}");
    }
    let left = |sql| count_in(&db, sql);
    assert_eq!(left("SELECT COUNT(*) FROM changes").await, 1);
    assert_eq!(
        left("SELECT COUNT(*) FROM sessions WHERE expires_at > 0").await,
        1
    );
    assert_eq!(left("SELECT COUNT(*) FROM user_tokens").await, 3);
    assert_eq!(left("SELECT COUNT(*) FROM outbox").await, 2);
    assert_eq!(
        left("SELECT COUNT(*) FROM repo_index_entries WHERE name = 'curl'").await,
        1,
        "wanted by a source without candidates"
    );
    assert_eq!(left("SELECT COUNT(*) FROM repo_index_entries").await, 1);
    assert_eq!(left("SELECT COUNT(*) FROM upstream").await, 2);
    assert_eq!(left("SELECT COUNT(*) FROM packages").await, 2);
}

#[tokio::test]
async fn a_second_run_deletes_nothing() {
    let db = Db::open_memory().unwrap();
    seed(&db).await;
    housekeep(&db, NOW, RETENTION_SECS).await.unwrap();

    let deleted = housekeep(&db, NOW, RETENTION_SECS).await.unwrap();

    assert!(deleted.values().all(|rows| *rows == 0), "{deleted:?}");
}

#[tokio::test]
async fn history_is_deleted_in_batches_until_none_is_left() {
    let db = Db::open_memory().unwrap();
    db.write(|conn| {
        conn.execute_batch(
            "INSERT INTO hosts (id, name, access, created_at) VALUES (1, 'web', 'public', 1)",
        )?;
        let mut insert = conn.prepare(
            "INSERT INTO changes (host_id, at, source_label, ecosystem, kind)
             VALUES (1, :at, 's', 'deb', 'added')",
        )?;
        for at in 0..1200 {
            insert.execute(rusqlite::named_params! { ":at": at })?;
        }
        Ok(())
    })
    .await
    .unwrap();

    let deleted = housekeep(&db, NOW, RETENTION_SECS).await.unwrap();

    assert_eq!(deleted["changes"], 1200);
    assert_eq!(count_in(&db, "SELECT COUNT(*) FROM changes").await, 0);
}
