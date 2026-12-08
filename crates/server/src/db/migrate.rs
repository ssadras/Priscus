use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use rusqlite::Connection;

use super::vacuum_into;

/// Append-only: index `i` brings the schema to `user_version == i + 1`.
const MIGRATIONS: &[&str] = &[include_str!("../../migrations/0001_init.sql")];

/// How many `.pre-v<N>` copies stay next to the database. Each upgrade adds one.
const KEPT_PRE_MIGRATION_BACKUPS: usize = 3;

/// Applies pending migrations in one transaction. With `path`, an existing database
/// is first copied to `<path>.pre-v<N>` (N is the version about to be applied) so an upgrade can be undone,
/// and only the newest `KEPT_PRE_MIGRATION_BACKUPS` such copies are kept.
pub fn migrate(conn: &Connection, path: Option<&Path>) -> anyhow::Result<()> {
    apply(conn, path, MIGRATIONS)
}

fn apply(conn: &Connection, path: Option<&Path>, migrations: &[&str]) -> anyhow::Result<()> {
    let latest = migrations.len() as i64;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > latest {
        bail!(
            "database is at schema version {version}, but this server only knows up to {latest}; upgrade the server"
        );
    }
    if version == latest {
        return Ok(());
    }
    let current =
        usize::try_from(version).with_context(|| format!("invalid schema version {version}"))?;

    if let (Some(path), true) = (path, current > 0) {
        let backup = pre_migration_backup(path, current + 1);
        // VACUUM INTO refuses an existing target, e.g. one left by an earlier failed upgrade.
        if backup.exists() {
            std::fs::remove_file(&backup)
                .with_context(|| format!("removing old backup {}", backup.display()))?;
        }
        vacuum_into(conn, &backup)?;
        prune_pre_migration_backups(path)?;
    }

    let tx = conn.unchecked_transaction()?;
    for (i, sql) in migrations.iter().enumerate().skip(current) {
        tx.execute_batch(sql)
            .with_context(|| format!("applying migration {:04}", i + 1))?;
    }
    tx.pragma_update(None, "user_version", latest)?;
    tx.commit()?;
    Ok(())
}

fn pre_migration_backup(path: &Path, version: usize) -> PathBuf {
    let mut backup = path.as_os_str().to_owned();
    backup.push(format!(".pre-v{version}"));
    PathBuf::from(backup)
}

fn prune_pre_migration_backups(path: &Path) -> anyhow::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let prefix = format!(
        "{}.pre-v",
        path.file_name()
            .with_context(|| format!("database path {} has no file name", path.display()))?
            .to_string_lossy()
    );
    let mut backups = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("listing {}", dir.display()))? {
        let entry = entry?;
        let name = entry.file_name();
        let version = name
            .to_string_lossy()
            .strip_prefix(&prefix)
            .and_then(|version| version.parse::<usize>().ok());
        if let Some(version) = version {
            backups.push((version, entry.path()));
        }
    }
    backups.sort_unstable_by_key(|(version, _)| std::cmp::Reverse(*version));
    for (_, old) in backups.into_iter().skip(KEPT_PRE_MIGRATION_BACKUPS) {
        std::fs::remove_file(&old)
            .with_context(|| format!("removing old backup {}", old.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    /// SHA-256 of `0001_init.sql` as released in v1.0.0. The file is frozen: schema changes go
    /// into new migrations.
    const FROZEN_0001_SHA256: &str =
        "67e4ecdd75bab52f2ed2faf23af4e98cce6a7a7b2b35a4665470df06337b6ae6";

    const SECOND_MIGRATION: &str = "ALTER TABLE users ADD COLUMN nickname TEXT;";

    /// A fresh empty directory per test: the workspace has no tempfile dependency.
    fn test_dir(test: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("priscus-migrate-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn open_at_version_1(path: &Path) -> Connection {
        let conn = Connection::open(path).unwrap();
        migrate(&conn, Some(path)).unwrap();
        conn.execute(
            "INSERT INTO users (email, name, created_at) VALUES ('a@example.com', 'A', 1)",
            [],
        )
        .unwrap();
        conn
    }

    fn pre_migration_versions(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".pre-v"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_frozen_0001_init_migration_is_unchanged() {
        let actual: String = Sha256::digest(MIGRATIONS[0].as_bytes())
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        assert_eq!(
            actual, FROZEN_0001_SHA256,
            "0001_init.sql changed after v1.0.0; add a new migration instead"
        );
    }

    #[test]
    fn upgrading_backs_up_first_and_keeps_the_data() {
        let dir = test_dir("upgrade");
        let path = dir.join("priscus.db");
        let conn = open_at_version_1(&path);
        assert_eq!(
            pre_migration_versions(&dir),
            Vec::<String>::new(),
            "a new database has nothing to back up"
        );

        apply(&conn, Some(&path), &[MIGRATIONS[0], SECOND_MIGRATION]).unwrap();

        let upgraded: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(upgraded, 2);
        assert_eq!(pre_migration_versions(&dir), ["priscus.db.pre-v2"]);
        let backup = crate::db::inspect(&dir.join("priscus.db.pre-v2")).unwrap();
        assert!(backup.is_intact());
        assert_eq!(
            backup.schema_version, 1,
            "the backup is the database before the migration"
        );
        assert_eq!(backup.row_counts["users"], 1);
        let users: i64 = conn
            .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
            .unwrap();
        assert_eq!(users, 1);
    }

    #[test]
    fn a_failing_migration_leaves_the_database_at_its_version_with_a_backup() {
        let dir = test_dir("failing");
        let path = dir.join("priscus.db");
        let conn = open_at_version_1(&path);

        let error = apply(
            &conn,
            Some(&path),
            &[MIGRATIONS[0], "ALTER TABLE nowhere ADD COLUMN x;"],
        )
        .unwrap_err();

        assert!(format!("{error:#}").contains("migration 0002"), "{error:#}");
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);
        assert_eq!(pre_migration_versions(&dir), ["priscus.db.pre-v2"]);
    }

    #[test]
    fn only_the_newest_pre_migration_backups_are_kept() {
        let dir = test_dir("pruning");
        let path = dir.join("priscus.db");
        let conn = open_at_version_1(&path);
        for version in 2..=5 {
            std::fs::write(pre_migration_backup(&path, version), "old").unwrap();
        }
        std::fs::write(dir.join("priscus.db.pre-vx"), "not a backup").unwrap();

        apply(&conn, Some(&path), &[MIGRATIONS[0], SECOND_MIGRATION]).unwrap();

        assert_eq!(
            pre_migration_versions(&dir),
            [
                "priscus.db.pre-v3",
                "priscus.db.pre-v4",
                "priscus.db.pre-v5",
                "priscus.db.pre-vx"
            ]
        );
    }

    #[test]
    fn a_database_that_is_up_to_date_is_not_backed_up() {
        let dir = test_dir("current");
        let path = dir.join("priscus.db");
        let conn = open_at_version_1(&path);
        migrate(&conn, Some(&path)).unwrap();
        assert_eq!(pre_migration_versions(&dir), Vec::<String>::new());
    }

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
