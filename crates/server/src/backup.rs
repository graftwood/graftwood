//! Backup and restore (task 8.6, ADR 0057).
//!
//! A backup is a directory:
//!
//! ```text
//! backup.json   what it is: format, time, schema version, whether it has blobs
//! meta.db       a consistent snapshot of the metadata database
//! blobs/        every blob file, laid out as in the live blob directory
//! ```
//!
//! Blobs never change once written, so repeating a backup into the same
//! directory copies only new blobs. The metadata snapshot is taken first and
//! blobs afterwards: a snapshot only names blobs that already exist, and
//! nothing deletes a blob except garbage collection, which keeps recent ones,
//! so every blob the snapshot needs is in the copy.
//!
//! Neither command needs the server stopped.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use graftwood_store::{FsBlobStore, SqliteStore};

const FORMAT: u32 = 1;
const MANIFEST: &str = "backup.json";
const DB: &str = "meta.db";
const BLOBS: &str = "blobs";

/// What a backup did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupReport {
    pub schema_version: u32,
    pub blobs_copied: u64,
    pub blobs_unchanged: u64,
    pub blob_bytes_copied: u64,
    /// The backup holds metadata only: the blob store is not a directory.
    pub metadata_only: bool,
}

/// What a restore did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreReport {
    pub schema_version: u32,
    pub blobs_copied: u64,
    /// Where the database and blob directory that were in the way went, if
    /// there were any.
    pub moved_aside: Vec<PathBuf>,
    pub repos: Vec<graftwood_core::RepoId>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Back up the database at `db` and the blob directory `blobs` (if the blobs
/// are in a directory) into `dest`.
pub fn backup(db: &Path, blobs: Option<&Path>, dest: &Path) -> Result<BackupReport, String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("cannot create {}: {e}", dest.display()))?;
    let target = dest.join(DB);
    // A previous backup's snapshot is replaced by a new one, through a
    // temporary name, so a failure leaves the old one whole.
    let tmp = dest.join(format!("{DB}.new"));
    let _ = std::fs::remove_file(&tmp);
    let schema_version = SqliteStore::snapshot(db, &tmp).map_err(|e| e.to_string())?;

    // Blobs after the snapshot, never before.
    let mut report = BackupReport {
        schema_version,
        blobs_copied: 0,
        blobs_unchanged: 0,
        blob_bytes_copied: 0,
        metadata_only: blobs.is_none(),
    };
    if let Some(blobs) = blobs {
        let store = FsBlobStore::open(blobs).map_err(|e| e.to_string())?;
        let stats = store
            .sync_to(&dest.join(BLOBS))
            .map_err(|e| e.to_string())?;
        report.blobs_copied = stats.copied;
        report.blobs_unchanged = stats.skipped;
        report.blob_bytes_copied = stats.bytes_copied;
    }

    // The new snapshot and its manifest go into place last, so a backup that
    // was interrupted earlier is never mistaken for a complete one.
    std::fs::rename(&tmp, &target).map_err(|e| format!("cannot finish the snapshot: {e}"))?;
    let manifest = serde_json::json!({
        "format": FORMAT,
        "created": now(),
        "version": env!("CARGO_PKG_VERSION"),
        "schema_version": schema_version,
        "has_blobs": blobs.is_some(),
    });
    std::fs::write(
        dest.join(MANIFEST),
        serde_json::to_vec_pretty(&manifest).expect("a JSON value"),
    )
    .map_err(|e| format!("cannot write the manifest: {e}"))?;
    Ok(report)
}

/// Put the backup in `src` where the live data goes: the database `db` and the
/// blob directory `blobs`. Refuses if either exists, unless `force`, which
/// moves them aside (never deletes them).
pub fn restore(
    src: &Path,
    db: &Path,
    blobs: Option<&Path>,
    force: bool,
) -> Result<RestoreReport, String> {
    let text = std::fs::read(src.join(MANIFEST))
        .map_err(|e| format!("{} is not a backup (no {MANIFEST}): {e}", src.display()))?;
    let manifest: serde_json::Value = serde_json::from_slice(&text)
        .map_err(|e| format!("the backup's {MANIFEST} is damaged: {e}"))?;
    if manifest["format"].as_u64() != Some(u64::from(FORMAT)) {
        return Err(format!(
            "this backup has format {}, and this graftwood restores format {FORMAT}",
            manifest["format"]
        ));
    }
    let schema_version = manifest["schema_version"].as_u64().unwrap_or(0) as u32;
    if schema_version > graftwood_store::sqlite::SCHEMA_VERSION {
        return Err(format!(
            "this backup was made by a newer graftwood (database schema {schema_version}, this one understands {}): upgrade first",
            graftwood_store::sqlite::SCHEMA_VERSION
        ));
    }
    let snapshot = src.join(DB);
    if !snapshot.is_file() {
        return Err(format!("the backup has no {DB}"));
    }
    let has_blobs = manifest["has_blobs"].as_bool().unwrap_or(false);
    if has_blobs && blobs.is_none() {
        return Err(
            "the backup has blobs but the configured blob store is not a directory: restore them with your storage provider's tools, or restore only the database with a configuration that names a directory".into(),
        );
    }

    let mut moved_aside = Vec::new();
    let mut clear = |path: &Path| -> Result<(), String> {
        if !path.exists() {
            return Ok(());
        }
        if !force {
            return Err(format!(
                "{} already exists: restoring over live data would lose it. Move it away, or use --force to have it moved aside",
                path.display()
            ));
        }
        let mut aside = path.as_os_str().to_owned();
        aside.push(format!(".before-restore-{}", now()));
        let aside = PathBuf::from(aside);
        std::fs::rename(path, &aside)
            .map_err(|e| format!("cannot move {} aside: {e}", path.display()))?;
        moved_aside.push(aside);
        Ok(())
    };
    clear(db)?;
    // The database's write-ahead files belong with it.
    for suffix in ["-wal", "-shm"] {
        let mut side = db.as_os_str().to_owned();
        side.push(suffix);
        clear(Path::new(&side))?;
    }
    if let Some(blobs) = blobs
        && has_blobs
    {
        clear(blobs)?;
    }

    if let Some(parent) = db.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let tmp = db.with_extension("restoring");
    std::fs::copy(&snapshot, &tmp).map_err(|e| format!("cannot copy the snapshot: {e}"))?;
    std::fs::rename(&tmp, db).map_err(|e| format!("cannot put the snapshot in place: {e}"))?;

    let mut blobs_copied = 0;
    if let (Some(blobs), true) = (blobs, has_blobs) {
        let from = FsBlobStore::open(src.join(BLOBS)).map_err(|e| e.to_string())?;
        blobs_copied = from.sync_to(blobs).map_err(|e| e.to_string())?.copied;
    }

    // Opening upgrades an older snapshot to this version's schema, and lists
    // what was restored.
    let repos = SqliteStore::open(db)
        .and_then(|s| s.repos())
        .map_err(|e| format!("the restored database does not open: {e}"))?;
    Ok(RestoreReport {
        schema_version,
        blobs_copied,
        moved_aside,
        repos,
    })
}
