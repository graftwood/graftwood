//! A durable store on SQLite (ADR 0013).
//!
//! One database file holds every repository. Tables are keyed by repository
//! name first, and IDs are stored as 32-byte blobs. The database runs in WAL
//! mode with full synchronization (and a full drive flush on macOS), so a
//! transaction that returned has reached disk, and readers never block the
//! writer.
//!
//! Every write that must be atomic (an append with its parent checks and
//! sequence number, a compare-and-swap with its log entry) runs in an
//! `IMMEDIATE` transaction. That takes SQLite's write lock up front, which
//! serializes writers across threads and across processes sharing the file.
//!
//! The schema is versioned with SQLite's `user_version` and upgraded in
//! transactions when a database is opened. A database written by a newer
//! version of this code is refused rather than risked.

mod ancestry;
mod changesets;
mod derived;
mod gitmap;
mod placements;
mod reclaim;
mod refs;
mod trees;

use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::{Connection, Transaction};

use crate::StoreError;

/// How long a writer waits for another process's write lock.
const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

type Migration = fn(&Transaction<'_>) -> rusqlite::Result<()>;

/// Schema upgrades in order. Entry `i` takes a database from version `i` to
/// `i + 1`. Never edit or reorder an entry that has shipped: add a new one.
const MIGRATIONS: &[Migration] = &[
    migrate_to_v1,
    migrate_to_v2,
    migrate_to_v3,
    migrate_to_v4,
    migrate_to_v5,
    migrate_to_v6,
    migrate_to_v7,
    migrate_to_v8,
];

/// The newest schema version this code understands.
pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

fn migrate_to_v1(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE changesets (
             repo    TEXT    NOT NULL,
             seq     INTEGER NOT NULL,
             id      BLOB    NOT NULL,
             encoded BLOB    NOT NULL,
             PRIMARY KEY (repo, seq)
         ) WITHOUT ROWID;
         CREATE UNIQUE INDEX changesets_by_id ON changesets (repo, id);",
    )
}

/// Add the ancestry index: a generation number per changeset and a table of
/// parent links, filled in for any changesets already stored.
fn migrate_to_v2(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE changesets ADD COLUMN generation INTEGER NOT NULL DEFAULT 0;
         CREATE TABLE changeset_parents (
             repo   TEXT    NOT NULL,
             child  BLOB    NOT NULL,
             ord    INTEGER NOT NULL,
             parent BLOB    NOT NULL,
             PRIMARY KEY (repo, child, ord)
         ) WITHOUT ROWID;",
    )?;
    ancestry::backfill(tx)
}

/// Add refs and their update log.
fn migrate_to_v3(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE refs (
             repo   TEXT NOT NULL,
             name   TEXT NOT NULL,
             target BLOB NOT NULL,
             PRIMARY KEY (repo, name)
         ) WITHOUT ROWID;
         CREATE TABLE ref_updates (
             repo TEXT    NOT NULL,
             seq  INTEGER NOT NULL,
             name TEXT    NOT NULL,
             old  BLOB,
             new  BLOB,
             PRIMARY KEY (repo, seq)
         ) WITHOUT ROWID;",
    )
}

/// Add derived data. This is an ordinary table rather than `WITHOUT ROWID`,
/// because values can be large and SQLite stores big rows better that way.
fn migrate_to_v4(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE derived (
             repo    TEXT    NOT NULL,
             kind    TEXT    NOT NULL,
             version INTEGER NOT NULL,
             id      BLOB    NOT NULL,
             value   BLOB    NOT NULL,
             PRIMARY KEY (repo, kind, version, id)
         );",
    )
}

/// Add tree objects.
/// Add placements: where each tree and blob has been put, for access control.
fn migrate_to_v6(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE placements (
             repo TEXT    NOT NULL,
             kind INTEGER NOT NULL,
             id   BLOB    NOT NULL,
             path TEXT    NOT NULL,
             PRIMARY KEY (repo, kind, id, path)
         ) WITHOUT ROWID;",
    )
}

/// Add what garbage collection needs: when each changeset was appended and
/// each tree last stored (existing rows count as new, so they get a full
/// retention period), and the highest log position ever used, so positions are
/// never reused after a changeset is collected.
fn migrate_to_v7(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "ALTER TABLE changesets ADD COLUMN created_at INTEGER NOT NULL DEFAULT 0;
         UPDATE changesets SET created_at = CAST(strftime('%s', 'now') AS INTEGER);
         ALTER TABLE trees ADD COLUMN touched_at INTEGER NOT NULL DEFAULT 0;
         UPDATE trees SET touched_at = CAST(strftime('%s', 'now') AS INTEGER);
         CREATE TABLE log_seq (
             repo TEXT    NOT NULL PRIMARY KEY,
             last INTEGER NOT NULL
         ) WITHOUT ROWID;",
    )
}

/// Add the git commit to changeset mapping (ADR 0068).
fn migrate_to_v8(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE git_commits (
             repo      TEXT NOT NULL,
             oid       BLOB NOT NULL,
             changeset BLOB NOT NULL,
             PRIMARY KEY (repo, oid)
         ) WITHOUT ROWID;
         CREATE INDEX git_commits_by_changeset ON git_commits (repo, changeset);",
    )
}

fn migrate_to_v5(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    tx.execute_batch(
        "CREATE TABLE trees (
             repo    TEXT NOT NULL,
             id      BLOB NOT NULL,
             encoded BLOB NOT NULL,
             PRIMARY KEY (repo, id)
         ) WITHOUT ROWID;",
    )
}

impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> Self {
        StoreError::backend(err)
    }
}

/// A store backed by one SQLite database.
pub struct SqliteStore {
    conn: Mutex<Connection>,
    /// Keeps a test database's directory alive until the store is dropped.
    /// Declared after `conn` so the database closes first.
    #[cfg(test)]
    _dir: Option<tempfile::TempDir>,
}

impl SqliteStore {
    /// Open or create the database at `path`, upgrading its schema if needed.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        Self::init(Connection::open(path)?)
    }

    /// A private in-memory database, for tests. It disappears when dropped.
    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    /// Write a consistent copy of the database at `src` to the new file
    /// `dest`, without changing `src` or stopping whoever is using it, and
    /// return the copy's schema version. The copy is compacted and not in WAL
    /// mode, so it is one self-contained file.
    pub fn snapshot(src: impl AsRef<Path>, dest: impl AsRef<Path>) -> Result<u32, StoreError> {
        let conn = Connection::open_with_flags(
            src.as_ref(),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        let dest = dest
            .as_ref()
            .to_str()
            .ok_or_else(|| StoreError::backend_msg("the snapshot path is not valid UTF-8"))?;
        conn.execute("VACUUM INTO ?1", [dest])?;
        let version = user_version(&conn)?;
        drop(conn);
        // The copy must open, be whole, and be a schema this code understands.
        let copy = Connection::open_with_flags(dest, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let verdict: String = copy.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if verdict != "ok" {
            return Err(StoreError::backend_msg(format!(
                "the snapshot failed SQLite's own integrity check: {verdict}"
            )));
        }
        Ok(version)
    }

    /// Every repository that has a changeset or a ref.
    pub fn repos(&self) -> Result<Vec<graftwood_core::RepoId>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare("SELECT repo FROM changesets UNION SELECT repo FROM refs ORDER BY repo")?;
            let names = stmt.query_map([], |row| row.get::<_, String>(0))?;
            let mut out = Vec::new();
            for name in names {
                out.push(graftwood_core::RepoId::new(&name?).map_err(StoreError::backend)?);
            }
            Ok(out)
        })
    }

    fn init(mut conn: Connection) -> Result<Self, StoreError> {
        conn.busy_timeout(BUSY_TIMEOUT)?;
        // Returns a row (the mode now in effect), so read it and ignore it.
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get::<_, String>(0))?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        // On macOS a plain fsync does not flush the drive's cache, so ask for
        // the full flush. Other platforms ignore this setting.
        conn.pragma_update(None, "fullfsync", "ON")?;
        migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            #[cfg(test)]
            _dir: None,
        })
    }

    /// A file-backed store in a temporary directory that is deleted when the
    /// store is dropped, for tests.
    #[cfg(test)]
    pub(crate) fn open_temp() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Self::open(dir.path().join("graftwood.db")).unwrap();
        store._dir = Some(dir);
        store
    }

    /// The schema version of the open database.
    pub fn schema_version(&self) -> Result<u32, StoreError> {
        self.with_conn(|conn| user_version(conn))
    }

    /// Run `f` with exclusive use of the connection.
    fn with_conn<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| StoreError::backend_msg("sqlite connection lock poisoned"))?;
        f(&mut conn)
    }
}

fn user_version(conn: &Connection) -> Result<u32, StoreError> {
    Ok(conn.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))?)
}

/// Bring the database up to [`SCHEMA_VERSION`], one transaction per step.
fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    let current = user_version(conn)?;
    if current > SCHEMA_VERSION {
        return Err(StoreError::backend_msg(format!(
            "database schema version {current} is newer than this build supports \
             ({SCHEMA_VERSION}); upgrade graftwood or use a different database"
        )));
    }
    for (index, step) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Another process may have upgraded while this one waited for the lock.
        if user_version(&tx)? as usize > index {
            continue;
        }
        step(&tx)?;
        tx.pragma_update(None, "user_version", index as u32 + 1)?;
        tx.commit()?;
    }
    Ok(())
}

/// Read a 32-byte ID back from a blob column.
fn id_bytes(raw: Vec<u8>) -> Result<[u8; 32], StoreError> {
    <[u8; 32]>::try_from(raw.as_slice()).map_err(|_| {
        StoreError::backend_msg(format!("stored ID has {} bytes, expected 32", raw.len()))
    })
}

/// Clamp a `u64` to what SQLite can store as a signed integer.
fn sql_int(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_database_is_at_the_latest_version() {
        let store = SqliteStore::open_in_memory().unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn reopening_keeps_the_version_and_does_not_rerun_migrations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graftwood.db");
        drop(SqliteStore::open(&path).unwrap());
        let again = SqliteStore::open(&path).unwrap();
        assert_eq!(again.schema_version().unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn a_newer_database_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graftwood.db");
        drop(SqliteStore::open(&path).unwrap());
        let raw = Connection::open(&path).unwrap();
        raw.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        drop(raw);

        let err = SqliteStore::open(&path).err().expect("must refuse");
        let message = err.to_string();
        assert!(message.contains("newer than this build"), "{message}");
    }

    #[test]
    fn the_database_uses_wal_and_full_sync() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::open(dir.path().join("g.db")).unwrap();
        store
            .with_conn(|conn| {
                let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
                assert_eq!(mode, "wal");
                let sync: i64 = conn.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
                assert_eq!(sync, 2, "FULL");
                let full: i64 = conn.query_row("PRAGMA fullfsync", [], |r| r.get(0))?;
                assert_eq!(full, 1);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn id_bytes_checks_the_length() {
        assert!(id_bytes(vec![0; 32]).is_ok());
        assert!(id_bytes(vec![0; 31]).is_err());
        assert!(id_bytes(vec![]).is_err());
    }
}
