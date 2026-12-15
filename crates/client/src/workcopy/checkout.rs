//! Writing files into a working copy.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use graftwood_core::{ChangesetId, FileMode, RepoId, RepoPath};
use graftwood_proto::FileEntry;

use super::scan::{Probe, now_ns, probe};
use super::sparse::{SparseSelector, normalize_sparse};
use super::state::{TrackedFile, WorkingCopy};
use super::{Result, WorkError};
use crate::fetch::{ObjectSource, Remote};

static TEMP: AtomicU64 = AtomicU64::new(0);

/// Make sure the directories above `rel` exist under `root` as real
/// directories. Refuses to go through a symlink, so a repository cannot make
/// a checkout write outside the working copy, or to a file where a directory
/// is needed.
pub(crate) fn ensure_parents(root: &Path, rel: &str) -> Result<PathBuf> {
    let mut dir = root.to_owned();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            break;
        }
        dir.push(part);
        match fs::symlink_metadata(&dir) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(WorkError::Refused(format!(
                    "{} is a symbolic link, and the checkout would write through it",
                    dir.display()
                )));
            }
            Ok(m) if m.is_dir() => {}
            Ok(_) => {
                return Err(WorkError::Refused(format!(
                    "{} is a file, but a directory is needed there",
                    dir.display()
                )));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => fs::create_dir(&dir)?,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(root.join(rel))
}

/// Write one file and return what it looks like on disk. The file appears
/// atomically: it is written under another name and renamed into place.
pub(crate) fn write_file(
    root: &Path,
    rel: &str,
    mode: FileMode,
    content: &[u8],
) -> Result<TrackedFile> {
    debug_assert!(
        Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    );
    let target = ensure_parents(root, rel)?;
    if let Ok(m) = fs::symlink_metadata(&target)
        && m.is_dir()
    {
        return Err(WorkError::Refused(format!(
            "{} is a directory, but a file belongs there",
            target.display()
        )));
    }
    let temp = target.with_file_name(format!(
        ".gw-tmp-{}-{}",
        std::process::id(),
        TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> Result<()> {
        if mode == FileMode::Symlink {
            use std::os::unix::ffi::OsStrExt;
            let link_target = std::ffi::OsStr::from_bytes(content);
            std::os::unix::fs::symlink(link_target, &temp)?;
        } else {
            fs::write(&temp, content)?;
            let bits = if mode == FileMode::Executable {
                0o755
            } else {
                0o644
            };
            fs::set_permissions(&temp, fs::Permissions::from_mode(bits))?;
        }
        fs::rename(&temp, &target)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result?;
    let Probe::File(disk) = probe(&target)? else {
        return Err(WorkError::State(format!(
            "{} vanished after being written",
            target.display()
        )));
    };
    Ok(TrackedFile {
        path: rel.to_owned(),
        blob: graftwood_core::BlobId::of(content),
        mode,
        size: disk.size,
        mtime_ns: disk.mtime_ns,
        recorded_ns: now_ns(),
    })
}

/// Remove a file and any directories it leaves empty, up to `root`.
#[allow(dead_code)] // Used by update (task 5.9).
pub(crate) fn remove_file(root: &Path, rel: &str) -> Result<()> {
    let target = root.join(rel);
    match fs::symlink_metadata(&target) {
        Ok(m) if m.is_dir() => return Ok(()),
        Ok(_) => fs::remove_file(&target)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let mut dir = target.parent().map(Path::to_owned);
    while let Some(d) = dir {
        if d == root || fs::remove_dir(&d).is_err() {
            break;
        }
        dir = d.parent().map(Path::to_owned);
    }
    Ok(())
}

/// Create a working copy in `root` holding the files of `changeset` that
/// the sparse set wants (all of them if it is empty, see [`SparseSelector`]). `root` is created if need be, and must be empty. The state
/// records the base only when every file is in place, so an interrupted
/// checkout is visibly unfinished, and running it again finishes it: files
/// already written are checked rather than fetched again.
pub fn checkout<S: ObjectSource>(
    root: &Path,
    repo: &RepoId,
    server: Option<&str>,
    remote: &mut Remote<'_, S>,
    changeset: &ChangesetId,
    sparse: &[String],
) -> Result<WorkingCopy> {
    let sparse = normalize_sparse(sparse)?;
    let selector = SparseSelector::new(sparse.clone());
    fs::create_dir_all(root)?;
    let mut wc = if WorkingCopy::state_dir(root).join("state.db").exists() {
        let wc = WorkingCopy::open(root)?;
        if wc.base()?.is_some() {
            return Err(WorkError::Refused(format!(
                "{} is already a working copy",
                root.display()
            )));
        }
        wc
    } else {
        if fs::read_dir(root)?.next().is_some() {
            return Err(WorkError::Refused(format!(
                "{} is not empty",
                root.display()
            )));
        }
        WorkingCopy::create(root, repo, server)?
    };
    let tree = remote.root_tree(changeset)?;
    let files = remote.list_files(&tree, &selector)?;
    write_files(&mut wc, remote, &files)?;
    wc.set_sparse(&sparse)?;
    wc.set_base(changeset, &tree)?;
    Ok(wc)
}

/// Write `files` into the working copy and record them, in one transaction
/// per batch so a crash loses at most a batch of bookkeeping.
pub(crate) fn write_files<S: ObjectSource>(
    wc: &mut WorkingCopy,
    remote: &mut Remote<'_, S>,
    files: &[(RepoPath, FileEntry)],
) -> Result<()> {
    for batch in files.chunks(200) {
        let mut written = Vec::with_capacity(batch.len());
        for (path, entry) in batch {
            let blob = remote.blob(&entry.blob)?;
            written.push(write_file(
                &wc.root,
                path.as_str(),
                entry.mode,
                blob.content(),
            )?);
        }
        wc.transaction(|tx| {
            for f in &written {
                tx.upsert(f)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}
