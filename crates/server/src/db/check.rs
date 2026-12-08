use std::collections::BTreeMap;
use std::path::Path;

use anyhow::Context;
use rusqlite::{Connection, OpenFlags};

/// What `inspect` finds in a database file.
#[derive(Debug)]
pub struct Health {
    /// The lines `PRAGMA integrity_check` returns, which is the single line `ok` for a sound file.
    pub integrity: Vec<String>,
    pub schema_version: i64,
    /// Rows per table, by table name.
    pub row_counts: BTreeMap<String, i64>,
}

impl Health {
    pub fn is_intact(&self) -> bool {
        self.integrity == ["ok"]
    }
}

/// Reads the database file at `path` without changing it: no migration, and no file is
/// created when `path` is missing.
pub fn inspect(path: &Path) -> anyhow::Result<Health> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("opening database {}", path.display()))?;
    inspect_open(&conn).with_context(|| format!("checking database {}", path.display()))
}

fn inspect_open(conn: &Connection) -> anyhow::Result<Health> {
    let integrity = conn
        .prepare("PRAGMA integrity_check")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let schema_version = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    let tables = conn
        .prepare(
            "SELECT name FROM sqlite_master
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY name",
        )?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut row_counts = BTreeMap::new();
    for table in tables {
        // Table names cannot be bound as parameters. These come from the file's own catalog.
        let count = conn.query_row(
            &format!("SELECT COUNT(*) FROM \"{}\"", table.replace('"', "\"\"")),
            [],
            |row| row.get(0),
        )?;
        row_counts.insert(table, count);
    }
    Ok(Health {
        integrity,
        schema_version,
        row_counts,
    })
}
