//! Writing files into a working copy.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use graftwood_core::{BlobId, ChangesetId, FileMode, RepoId, RepoPath};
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
#[cfg(test)]
pub(crate) fn ensure_parents(root: &Path, rel: &str) -> Result<PathBuf> {
    ensure_parents_cached(root, rel, &mut HashSet::new())
}

/// The same, remembering directories already checked, so the many files of
/// one directory check it once.
pub(crate) fn ensure_parents_cached(
    root: &Path,
    rel: &str,
    known: &mut HashSet<String>,
) -> Result<PathBuf> {
    let parent = rel.rsplit_once('/').map_or("", |(dir, _)| dir);
    if parent.is_empty() || known.contains(parent) {
        return Ok(root.join(rel));
    }
    let mut dir = root.to_owned();
    let mut prefix = String::new();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            break;
        }
        dir.push(part);
        if !prefix.is_empty() {
            prefix.push('/');
        }
        prefix.push_str(part);
        if known.contains(&prefix) {
            continue;
        }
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
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => match fs::create_dir(&dir) {
                Ok(()) => {}
                // Another writer made it first: fine if it is a real directory.
                Err(e)
                    if e.kind() == std::io::ErrorKind::AlreadyExists
                        && fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) => {}
                Err(e) => return Err(e.into()),
            },
            Err(e) => return Err(e.into()),
        }
        known.insert(prefix.clone());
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
    write_file_known(root, rel, mode, content, None, &mut HashSet::new())
}

/// [`write_file`] for a caller that already knows the content's ID (it was
/// checked when it was read) and keeps the set of directories it has made
/// sure of, which saves hashing the content again and re-checking every
/// directory for every file.
pub(crate) fn write_file_known(
    root: &Path,
    rel: &str,
    mode: FileMode,
    content: &[u8],
    blob: Option<BlobId>,
    known_dirs: &mut HashSet<String>,
) -> Result<TrackedFile> {
    debug_assert!(
        Path::new(rel)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    );
    let target = ensure_parents_cached(root, rel, known_dirs)?;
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
    let blob = blob.unwrap_or_else(|| BlobId::of(content));
    let result = (|| -> Result<(u64, i64)> {
        if mode == FileMode::Symlink {
            use std::os::unix::ffi::OsStrExt;
            let link_target = std::ffi::OsStr::from_bytes(content);
            std::os::unix::fs::symlink(link_target, &temp)?;
            fs::rename(&temp, &target)?;
            let Probe::File(disk) = probe(&target)? else {
                return Err(WorkError::State(format!(
                    "{} vanished after being written",
                    target.display()
                )));
            };
            return Ok((disk.size, disk.mtime_ns));
        }
        // Everything about the file is learned from the open handle, which
        // saves a chmod, a stat and a probe by path.
        let bits = if mode == FileMode::Executable {
            0o755
        } else {
            0o644
        };
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(content)?;
        file.set_permissions(fs::Permissions::from_mode(bits))?;
        let meta = file.metadata()?;
        drop(file);
        fs::rename(&temp, &target)?;
        Ok((meta.len(), meta.mtime() * 1_000_000_000 + meta.mtime_nsec()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    let (size, mtime_ns) = result?;
    Ok(TrackedFile {
        path: rel.to_owned(),
        blob,
        mode,
        size,
        mtime_ns,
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
///
/// The files are independent, so they are written by several threads at once,
/// each taking a run of neighbours (and so of the same directories). A blob
/// that is not in the cache (the fetch before the checkout normally filled it)
/// is fetched afterwards, one at a time, which is the only part that needs the
/// connection.
pub(crate) fn write_files<S: ObjectSource>(
    wc: &mut WorkingCopy,
    remote: &mut Remote<'_, S>,
    files: &[(RepoPath, FileEntry)],
) -> Result<()> {
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .clamp(1, 8);
    for batch in files.chunks(2000) {
        let root = &wc.root;
        let cache = remote.cache;
        let per_thread = batch.len().div_ceil(threads).max(1);
        let parts: Vec<Result<Vec<Option<TrackedFile>>>> = std::thread::scope(|scope| {
            let handles: Vec<_> = batch
                .chunks(per_thread)
                .map(|part| {
                    scope.spawn(move || {
                        let mut dirs = HashSet::new();
                        part.iter()
                            .map(|(path, entry)| match cache.get_blob(&entry.blob) {
                                Some(blob) => write_file_known(
                                    root,
                                    path.as_str(),
                                    entry.mode,
                                    blob.content(),
                                    Some(entry.blob),
                                    &mut dirs,
                                )
                                .map(Some),
                                None => Ok(None),
                            })
                            .collect()
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("a checkout writer panicked"))
                .collect()
        });
        let mut written: Vec<Option<TrackedFile>> = Vec::with_capacity(batch.len());
        for part in parts {
            written.extend(part?);
        }
        let mut dirs = HashSet::new();
        let mut rows = Vec::with_capacity(batch.len());
        for (slot, (path, entry)) in written.into_iter().zip(batch) {
            rows.push(match slot {
                Some(done) => done,
                None => {
                    let blob = remote.blob(&entry.blob)?;
                    write_file_known(
                        &wc.root,
                        path.as_str(),
                        entry.mode,
                        blob.content(),
                        Some(entry.blob),
                        &mut dirs,
                    )?
                }
            });
        }
        wc.transaction(|tx| {
            for f in &rows {
                tx.upsert(f)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}
