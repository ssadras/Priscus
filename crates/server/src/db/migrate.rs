use std::path::Path;

use anyhow::{Context, bail};
use rusqlite::Connection;

use super::vacuum_into;

/// Append-only: index `i` brings the schema to `user_version == i + 1`.
const MIGRATIONS: &[&str] = &[include_str!("../../migrations/0001_init.sql")];

const LATEST: i64 = MIGRATIONS.len() as i64;

/// Applies pending migrations in one transaction. With `path`, an existing database
/// is first copied to `<path>.pre-v<N>` (N is the version about to be applied) so an upgrade can be undone.
pub fn migrate(conn: &Connection, path: Option<&Path>) -> anyhow::Result<()> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > LATEST {
        bail!(
            "database is at schema version {version}, but this server only knows up to {LATEST}; upgrade the server"
        );
    }
    if version == LATEST {
        return Ok(());
    }
    let current =
        usize::try_from(version).with_context(|| format!("invalid schema version {version}"))?;

    if let (Some(path), true) = (path, current > 0) {
        let mut backup = path.as_os_str().to_owned();
        backup.push(format!(".pre-v{}", current + 1));
        let backup = Path::new(&backup);
        // VACUUM INTO refuses an existing target, e.g. one left by an earlier failed upgrade.
        if backup.exists() {
            std::fs::remove_file(backup)
                .with_context(|| format!("removing old backup {}", backup.display()))?;
        }
        vacuum_into(conn, backup)?;
    }

    let tx = conn.unchecked_transaction()?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
        tx.execute_batch(sql)
            .with_context(|| format!("applying migration {:04}", i + 1))?;
    }
    tx.pragma_update(None, "user_version", LATEST)?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_the_schema_and_sets_user_version() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn, None).unwrap();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);
        let tables: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'table'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tables, 19);
    }

    #[test]
    fn running_twice_changes_nothing() {
        let conn = Connection::open_in_memory().unwrap();
        migrate(&conn, None).unwrap();
        migrate(&conn, None).unwrap();
    }

    #[test]
    fn refuses_a_newer_database() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
        assert!(migrate(&conn, None).is_err());
    }
}
