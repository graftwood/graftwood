//! The state database of a working copy.

use std::path::{Path, PathBuf};

use graftwood_core::{BlobId, ChangesetId, FileMode, RepoId, TreeId};
use rusqlite::{Connection, OptionalExtension, params};

use super::{Result, WorkError};

/// Bumped when the schema changes. Older databases are refused, never
/// guessed at.
const SCHEMA_VERSION: i64 = 1;

/// A file the working copy tracks: what it was at the base, and what it
/// looked like on disk when it was last written or verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackedFile {
    pub path: String,
    pub blob: BlobId,
    pub mode: FileMode,
    pub size: u64,
    pub mtime_ns: i64,
    /// When this row's stat was recorded. A file modified close to then may
    /// have changed again without its stat showing it, so it is re-read.
    pub recorded_ns: i64,
}

pub(crate) fn mode_to_i64(mode: FileMode) -> i64 {
    i64::from(mode.tag())
}

fn mode_from_i64(v: i64) -> Option<FileMode> {
    u8::try_from(v).ok().and_then(FileMode::from_tag)
}

pub struct WorkingCopy {
    pub(crate) root: PathBuf,
    pub(crate) db: Connection,
}

impl WorkingCopy {
    pub fn state_dir(root: &Path) -> PathBuf {
        root.join(".gw")
    }

    /// Create the metadata of a new working copy in `root`, which must exist.
    /// `server` is written to the working copy's configuration, so commands
    /// run inside it need no flags.
    pub fn create(root: &Path, repo: &RepoId, server: Option<&str>) -> Result<Self> {
        let dir = Self::state_dir(root);
        if dir.exists() {
            return Err(WorkError::Refused(format!(
                "{} is already a working copy",
                root.display()
            )));
        }
        std::fs::create_dir_all(&dir)?;
        let mut config = format!("repo = {:?}\n", repo.as_str());
        if let Some(server) = server {
            config.push_str(&format!("server = {server:?}\n"));
        }
        std::fs::write(dir.join("config.toml"), config)?;
        let db = Connection::open(dir.join("state.db"))?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL) WITHOUT ROWID;
             CREATE TABLE files (
                 path TEXT PRIMARY KEY,
                 blob BLOB NOT NULL,
                 mode INTEGER NOT NULL,
                 size INTEGER NOT NULL,
                 mtime_ns INTEGER NOT NULL,
                 recorded_ns INTEGER NOT NULL
             ) WITHOUT ROWID;",
        )?;
        let wc = Self {
            root: root.to_owned(),
            db,
        };
        wc.set_meta("version", SCHEMA_VERSION.to_string().as_bytes())?;
        wc.set_meta("repo", repo.as_str().as_bytes())?;
        Ok(wc)
    }

    /// Open the working copy rooted at `root`.
    pub fn open(root: &Path) -> Result<Self> {
        let path = Self::state_dir(root).join("state.db");
        if !path.exists() {
            return Err(WorkError::State(format!(
                "{} is not a working copy (there is no .gw/state.db)",
                root.display()
            )));
        }
        let db = Connection::open(&path)?;
        db.execute_batch("PRAGMA synchronous = NORMAL;")?;
        let wc = Self {
            root: root.to_owned(),
            db,
        };
        let version = wc
            .meta("version")?
            .and_then(|v| String::from_utf8(v).ok())
            .and_then(|v| v.parse::<i64>().ok());
        if version != Some(SCHEMA_VERSION) {
            return Err(WorkError::State(format!(
                "this working copy's state is version {version:?}, but this gw understands version {SCHEMA_VERSION}"
            )));
        }
        Ok(wc)
    }

    /// Find the working copy containing `start`, looking in each parent
    /// directory in turn.
    pub fn discover(start: &Path) -> Result<Self> {
        let start = std::fs::canonicalize(start)?;
        for dir in start.ancestors() {
            if Self::state_dir(dir).join("state.db").exists() {
                return Self::open(dir);
            }
        }
        Err(WorkError::State(format!(
            "{} is not inside a working copy",
            start.display()
        )))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn meta(&self, key: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .db
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    pub(crate) fn set_meta(&self, key: &str, value: &[u8]) -> Result<()> {
        self.db.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn repo(&self) -> Result<RepoId> {
        let raw = self
            .meta("repo")?
            .ok_or_else(|| WorkError::State("the state has no repository".into()))?;
        RepoId::new(&String::from_utf8_lossy(&raw))
            .map_err(|e| WorkError::State(format!("bad repository in the state: {e}")))
    }

    /// The changeset this working copy is based on, or `None` before a
    /// checkout has finished.
    pub fn base(&self) -> Result<Option<ChangesetId>> {
        self.id_meta("base").map(|o| o.map(ChangesetId::from_bytes))
    }

    pub fn base_tree(&self) -> Result<Option<TreeId>> {
        self.id_meta("base_tree").map(|o| o.map(TreeId::from_bytes))
    }

    fn id_meta(&self, key: &str) -> Result<Option<[u8; 32]>> {
        match self.meta(key)? {
            None => Ok(None),
            Some(v) => <[u8; 32]>::try_from(v.as_slice())
                .map(Some)
                .map_err(|_| WorkError::State(format!("the state's {key} is damaged"))),
        }
    }

    pub(crate) fn set_base(&self, changeset: &ChangesetId, tree: &TreeId) -> Result<()> {
        self.set_meta("base", changeset.as_bytes())?;
        self.set_meta("base_tree", tree.as_bytes())
    }

    /// The directories a sparse working copy has, or none for a full one.
    pub fn sparse(&self) -> Result<Vec<String>> {
        Ok(match self.meta("sparse")? {
            None => Vec::new(),
            Some(v) => String::from_utf8_lossy(&v)
                .lines()
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect(),
        })
    }

    pub(crate) fn set_sparse(&self, dirs: &[String]) -> Result<()> {
        self.set_meta("sparse", dirs.join("\n").as_bytes())
    }

    pub fn tracked(&self) -> Result<Vec<TrackedFile>> {
        let mut stmt = self.db.prepare(
            "SELECT path, blob, mode, size, mtime_ns, recorded_ns FROM files ORDER BY path",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (path, blob, mode, size, mtime_ns, recorded_ns) = row?;
            let blob = <[u8; 32]>::try_from(blob.as_slice()).map_err(|_| {
                WorkError::State(format!("the state's record of {path} is damaged"))
            })?;
            let mode = mode_from_i64(mode).ok_or_else(|| {
                WorkError::State(format!("the state's record of {path} is damaged"))
            })?;
            out.push(TrackedFile {
                path,
                blob: BlobId::from_bytes(blob),
                mode,
                size: u64::try_from(size).unwrap_or(0),
                mtime_ns,
                recorded_ns,
            });
        }
        Ok(out)
    }

    /// The tracked files at `rel` or under it (when it is a directory).
    pub(crate) fn tracked_within(&self, rel: &str) -> Result<Vec<TrackedFile>> {
        // Everything under `rel/` sorts between "rel/" and "rel0", since '0'
        // is the character after '/'.
        let mut stmt = self.db.prepare(
            "SELECT path, blob, mode, size, mtime_ns, recorded_ns FROM files
             WHERE path = ?1 OR (path >= ?2 AND path < ?3) ORDER BY path",
        )?;
        let rows = stmt.query_map(params![rel, format!("{rel}/"), format!("{rel}0")], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (path, blob, mode, size, mtime_ns, recorded_ns) = row?;
            let blob = <[u8; 32]>::try_from(blob.as_slice()).map_err(|_| {
                WorkError::State(format!("the state's record of {path} is damaged"))
            })?;
            let mode = mode_from_i64(mode).ok_or_else(|| {
                WorkError::State(format!("the state's record of {path} is damaged"))
            })?;
            out.push(TrackedFile {
                path,
                blob: BlobId::from_bytes(blob),
                mode,
                size: u64::try_from(size).unwrap_or(0),
                mtime_ns,
                recorded_ns,
            });
        }
        Ok(out)
    }

    /// Remember several files' stats in one transaction. One transaction per
    /// file made a scan that touched a whole checkout slower than reading it.
    pub(crate) fn upsert_many(&self, rows: &[TrackedFile]) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let tx = self.db.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO files (path, blob, mode, size, mtime_ns, recorded_ns) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(path) DO UPDATE SET blob = excluded.blob, mode = excluded.mode, size = excluded.size,
                     mtime_ns = excluded.mtime_ns, recorded_ns = excluded.recorded_ns",
            )?;
            for f in rows {
                stmt.execute(params![
                    f.path,
                    f.blob.as_bytes().as_slice(),
                    mode_to_i64(f.mode),
                    f.size as i64,
                    f.mtime_ns,
                    f.recorded_ns
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn remove(&self, path: &str) -> Result<()> {
        self.db
            .execute("DELETE FROM files WHERE path = ?1", [path])?;
        Ok(())
    }

    pub(crate) fn upsert(&self, f: &TrackedFile) -> Result<()> {
        self.db.execute(
            "INSERT INTO files (path, blob, mode, size, mtime_ns, recorded_ns) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(path) DO UPDATE SET blob = excluded.blob, mode = excluded.mode, size = excluded.size,
                 mtime_ns = excluded.mtime_ns, recorded_ns = excluded.recorded_ns",
            params![f.path, f.blob.as_bytes().as_slice(), mode_to_i64(f.mode), f.size as i64, f.mtime_ns, f.recorded_ns],
        )?;
        Ok(())
    }

    /// Run `work` in one transaction, so a failure leaves the state as it was.
    pub(crate) fn transaction<T>(
        &mut self,
        work: impl FnOnce(&WorkingCopyTx<'_>) -> Result<T>,
    ) -> Result<T> {
        let tx = self.db.transaction()?;
        let result = work(&WorkingCopyTx { tx: &tx })?;
        tx.commit()?;
        Ok(result)
    }
}

/// A view of the state inside a transaction.
pub(crate) struct WorkingCopyTx<'a> {
    tx: &'a rusqlite::Transaction<'a>,
}

impl WorkingCopyTx<'_> {
    pub(crate) fn remove(&self, path: &str) -> Result<()> {
        self.tx
            .execute("DELETE FROM files WHERE path = ?1", [path])?;
        Ok(())
    }

    pub(crate) fn upsert(&self, f: &TrackedFile) -> Result<()> {
        self.tx.execute(
            "INSERT INTO files (path, blob, mode, size, mtime_ns, recorded_ns) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(path) DO UPDATE SET blob = excluded.blob, mode = excluded.mode, size = excluded.size,
                 mtime_ns = excluded.mtime_ns, recorded_ns = excluded.recorded_ns",
            params![f.path, f.blob.as_bytes().as_slice(), mode_to_i64(f.mode), f.size as i64, f.mtime_ns, f.recorded_ns],
        )?;
        Ok(())
    }

    pub(crate) fn set_meta(&self, key: &str, value: &[u8]) -> Result<()> {
        self.tx.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}
