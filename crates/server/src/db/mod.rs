mod check;
mod migrate;

use std::fs::OpenOptions;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Context;
use rusqlite::{Connection, OpenFlags};

pub use check::{Health, inspect};
pub use migrate::migrate;

const READERS: usize = 4;

const PRAGMAS: &str = "
    PRAGMA synchronous = NORMAL;
    PRAGMA foreign_keys = ON;
    PRAGMA busy_timeout = 5000;
    PRAGMA cache_size = -4000;
    PRAGMA temp_store = MEMORY;
";

/// One writer and a few read-only connections. All SQL runs on blocking threads.
pub struct Db {
    writer: Mutex<Connection>,
    readers: Vec<Mutex<Connection>>,
    next_reader: AtomicUsize,
}

impl Db {
    /// Opens the database file, creating it and applying pending migrations.
    pub fn open(path: &Path) -> anyhow::Result<Arc<Db>> {
        let target = path
            .to_str()
            .with_context(|| format!("database path {} is not valid UTF-8", path.display()))?;
        let writer = connect(target)?;
        writer.execute_batch("PRAGMA journal_mode = WAL")?;
        migrate(&writer, Some(path))?;
        Db::with_readers(target, writer)
    }

    /// A private in-memory database for tests. Shared cache lets the readers see the writer's data.
    pub fn open_memory() -> anyhow::Result<Arc<Db>> {
        let mut id = [0u8; 8];
        getrandom::fill(&mut id).context("reading random bytes")?;
        let target = format!(
            "file:priscus-{:x}?mode=memory&cache=shared",
            u64::from_le_bytes(id)
        );
        let writer = connect(&target)?;
        migrate(&writer, None)?;
        Db::with_readers(&target, writer)
    }

    fn with_readers(target: &str, writer: Connection) -> anyhow::Result<Arc<Db>> {
        let readers = (0..READERS)
            .map(|_| {
                let reader = connect(target)?;
                reader.execute_batch("PRAGMA query_only = ON")?;
                Ok(Mutex::new(reader))
            })
            .collect::<anyhow::Result<_>>()?;
        Ok(Arc::new(Db {
            writer: Mutex::new(writer),
            readers,
            next_reader: AtomicUsize::new(0),
        }))
    }

    pub async fn read<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let db = self.clone();
        let value = tokio::task::spawn_blocking(move || {
            let i = db.next_reader.fetch_add(1, Ordering::Relaxed) % READERS;
            f(&db.readers[i].lock().expect("reader mutex poisoned"))
        })
        .await??;
        Ok(value)
    }

    /// Runs `f` in a transaction on the writer and commits it if `f` succeeds.
    pub async fn write<T: Send + 'static>(
        self: &Arc<Self>,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let db = self.clone();
        let value = tokio::task::spawn_blocking(move || {
            let mut writer = db.writer.lock().expect("writer mutex poisoned");
            let tx = writer.transaction()?;
            let value = f(&tx)?;
            tx.commit()?;
            Ok::<_, rusqlite::Error>(value)
        })
        .await??;
        Ok(value)
    }
}

fn connect(target: &str) -> anyhow::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(target, flags)
        .with_context(|| format!("opening database {target}"))?;
    conn.execute_batch(PRAGMAS)?;
    Ok(conn)
}

/// Writes a consistent copy of the database `conn` is open on to `dest`, readable by its
/// owner only because the file holds password hashes. It refuses to replace a file.
fn vacuum_into(conn: &Connection, dest: &Path) -> anyhow::Result<()> {
    let dest_text = dest
        .to_str()
        .with_context(|| format!("backup path {} is not valid UTF-8", dest.display()))?;
    // VACUUM INTO accepts an empty file, so creating it first fixes its mode before any data
    // is written, and create_new keeps the refusal to overwrite.
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dest)
        .with_context(|| format!("creating backup {}", dest.display()))?;
    let copied = conn
        .execute("VACUUM INTO ?1", [dest_text])
        .with_context(|| format!("writing backup {}", dest.display()));
    if copied.is_err() {
        // A failed copy leaves the empty file behind, which would block the next attempt.
        std::fs::remove_file(dest).with_context(|| format!("removing {}", dest.display()))?;
    }
    copied.map(drop)
}

/// Copies the database at `db_path` to `dest` while a server may be using it, then checks
/// the copy. Fails if there is no database, rather than creating an empty one to copy.
pub fn backup_file(db_path: &Path, dest: &Path) -> anyhow::Result<Health> {
    let source = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .with_context(|| format!("opening database {}", db_path.display()))?;
    source.execute_batch("PRAGMA busy_timeout = 5000")?;
    vacuum_into(&source, dest)?;
    let health = inspect(dest)?;
    anyhow::ensure!(
        health.is_intact(),
        "the backup {} failed its integrity check: {}",
        dest.display(),
        health.integrity.join("; ")
    );
    Ok(health)
}
