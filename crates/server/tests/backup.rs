use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use priscus_server::db::{Db, backup_file, inspect};

/// A fresh empty directory per test: the workspace has no tempfile dependency.
fn test_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("priscus-backup-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
async fn a_backup_taken_while_the_server_runs_restores_to_the_same_data() {
    let dir = test_dir("round-trip");
    let live = dir.join("priscus.db");
    let db = Db::open(&live).unwrap();
    db.write(|conn| {
        conn.execute_batch(
            "INSERT INTO users (email, name, created_at) VALUES ('a@example.com', 'A', 1), ('b@example.com', 'B', 2);
             INSERT INTO environments (name) VALUES ('cloud');",
        )
    })
    .await
    .unwrap();

    let backup = dir.join("priscus-backup.db");
    let health = backup_file(&live, &backup).unwrap();

    assert!(health.is_intact());
    assert_eq!(health.schema_version, 1);
    assert_eq!(health.row_counts["users"], 2);
    assert_eq!(health.row_counts["environments"], 1);

    // Restoring is putting the file back: a server opens it like any database.
    let restored_dir = test_dir("round-trip-restored");
    std::fs::copy(&backup, restored_dir.join("priscus.db")).unwrap();
    let restored = Db::open(&restored_dir.join("priscus.db")).unwrap();
    let emails: Vec<String> = restored
        .read(|conn| {
            conn.prepare("SELECT email FROM users ORDER BY email")?
                .query_map([], |row| row.get(0))?
                .collect()
        })
        .await
        .unwrap();
    assert_eq!(emails, ["a@example.com", "b@example.com"]);
}

#[tokio::test]
async fn a_backup_is_readable_by_its_owner_only() {
    let dir = test_dir("mode");
    let live = dir.join("priscus.db");
    Db::open(&live).unwrap();
    let backup = dir.join("copy.db");

    backup_file(&live, &backup).unwrap();

    let mode = std::fs::metadata(&backup).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[tokio::test]
async fn a_backup_does_not_overwrite_a_file() {
    let dir = test_dir("overwrite");
    let live = dir.join("priscus.db");
    Db::open(&live).unwrap();
    let target = dir.join("precious.db");
    std::fs::write(&target, "keep me").unwrap();

    let error = backup_file(&live, &target).unwrap_err();

    assert!(format!("{error:#}").contains("precious.db"), "{error:#}");
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep me");
}

#[test]
fn backing_up_a_missing_database_fails_without_creating_one() {
    let dir = test_dir("missing");
    let live = dir.join("priscus.db");

    let error = backup_file(&live, &dir.join("copy.db")).unwrap_err();

    assert!(format!("{error:#}").contains("priscus.db"), "{error:#}");
    assert!(!live.exists(), "the missing database was created");
    assert!(!dir.join("copy.db").exists());
}

#[test]
fn inspecting_a_file_that_is_not_a_database_fails() {
    let dir = test_dir("garbage");
    let path = dir.join("priscus.db");
    std::fs::write(
        &path,
        "this is not sqlite, but long enough to look like a file",
    )
    .unwrap();

    assert!(inspect(&path).is_err());
}
