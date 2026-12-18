//! Finding what changed in a working copy.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use graftwood_core::{BlobId, ChangesetId, FileMode};

use super::state::{TrackedFile, WorkingCopy};
use super::{Result, WorkError};
use crate::ignore::IgnoreRules;

/// A file whose modification time is within this long of when its stat was
/// recorded may have been written again in the same instant, which the stat
/// could not show. Such a file is always read.
const RACY_NS: i64 = 2_000_000_000;

/// One difference between the working copy and its base.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkChange {
    /// A tracked file whose content or mode changed. `blob` and `mode` are
    /// what it is now.
    Modified {
        path: String,
        blob: BlobId,
        mode: FileMode,
    },
    /// A file that is not tracked and not ignored.
    Added {
        path: String,
        blob: BlobId,
        mode: FileMode,
    },
    /// A tracked file that is gone.
    Deleted { path: String },
}

impl WorkChange {
    pub fn path(&self) -> &str {
        match self {
            Self::Modified { path, .. } | Self::Added { path, .. } | Self::Deleted { path } => path,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub base: Option<ChangesetId>,
    /// Sorted by path.
    pub changes: Vec<WorkChange>,
    /// Files that are not regular files or symlinks (sockets, pipes, devices),
    /// which are not tracked.
    pub skipped: Vec<String>,
}

impl Status {
    pub fn is_clean(&self) -> bool {
        self.changes.is_empty()
    }
}

pub(crate) fn now_ns() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as i64)
}

/// What is on disk at a path.
pub(crate) struct OnDisk {
    pub mode: FileMode,
    pub size: u64,
    pub mtime_ns: i64,
}

pub(crate) enum Probe {
    Missing,
    Directory,
    Other,
    File(OnDisk),
}

pub(crate) fn probe(path: &Path) -> Result<Probe> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error() == Some(20) => {
            return Ok(Probe::Missing);
        }
        Err(e) => return Err(e.into()),
    };
    let ft = meta.file_type();
    if ft.is_dir() {
        return Ok(Probe::Directory);
    }
    let mode = if ft.is_symlink() {
        FileMode::Symlink
    } else if ft.is_file() {
        if meta.permissions().mode() & 0o111 != 0 {
            FileMode::Executable
        } else {
            FileMode::Regular
        }
    } else {
        // Sockets, pipes and devices are not tracked.
        return Ok(Probe::Other);
    };
    Ok(Probe::File(OnDisk {
        mode,
        size: meta.len(),
        mtime_ns: meta.mtime() * 1_000_000_000 + meta.mtime_nsec(),
    }))
}

/// The content of a file as a blob would hold it: its bytes, or for a symlink
/// its target.
pub(crate) fn read_content(path: &Path, mode: FileMode) -> Result<Vec<u8>> {
    if mode == FileMode::Symlink {
        use std::os::unix::ffi::OsStrExt;
        Ok(fs::read_link(path)?.as_os_str().as_bytes().to_vec())
    } else {
        Ok(fs::read(path)?)
    }
}

fn hash(path: &Path, mode: FileMode) -> Result<BlobId> {
    let content = read_content(path, mode)?;
    if content.len() as u64 > graftwood_core::MAX_BLOB_SIZE {
        return Err(WorkError::Refused(format!(
            "{} is {} bytes, over the {} byte limit for a file",
            path.display(),
            content.len(),
            graftwood_core::MAX_BLOB_SIZE
        )));
    }
    Ok(BlobId::of(&content))
}

impl WorkingCopy {
    /// Compare the working copy with its base.
    pub fn status(&self) -> Result<Status> {
        let tracked = self.tracked()?;
        let by_path: HashMap<&str, &TrackedFile> =
            tracked.iter().map(|t| (t.path.as_str(), t)).collect();
        let mut changes = Vec::new();
        let mut refreshed: Vec<TrackedFile> = Vec::new();

        for t in &tracked {
            changes.extend(self.check_tracked(t, &mut refreshed)?);
        }

        let mut skipped = Vec::new();
        let mut rules = IgnoreRules::with_defaults();
        self.walk_untracked(
            &self.root,
            "",
            &by_path,
            &mut rules,
            &mut changes,
            &mut skipped,
        )?;

        // Best effort: a failure to remember a stat only costs a re-read.
        let _ = self.upsert_many(&refreshed);
        changes.sort_by(|a, b| a.path().cmp(b.path()));
        skipped.sort();
        Ok(Status {
            base: self.base()?,
            changes,
            skipped,
        })
    }

    /// What changed at the given paths only (files, or directories for
    /// everything under them): the work `gw commit PATH` needs, without
    /// looking at the rest of a large working copy. An ignored file is not
    /// reported unless it is tracked; naming one on purpose is the caller's
    /// to handle.
    pub fn status_within(&self, selected: &[String]) -> Result<Status> {
        let mut tracked: Vec<TrackedFile> = Vec::new();
        let mut wanted: Vec<&str> = Vec::new();
        for name in selected {
            let rel = name.trim_matches('/');
            if rel.is_empty() {
                // The whole working copy.
                return self.status();
            }
            if rel == ".gw" || rel.starts_with(".gw/") {
                continue;
            }
            tracked.extend(self.tracked_within(rel)?);
            wanted.push(rel);
        }
        tracked.sort_by(|a, b| a.path.cmp(&b.path));
        tracked.dedup_by(|a, b| a.path == b.path);
        let by_path: HashMap<&str, &TrackedFile> =
            tracked.iter().map(|t| (t.path.as_str(), t)).collect();

        let mut changes = Vec::new();
        let mut refreshed: Vec<TrackedFile> = Vec::new();
        for t in &tracked {
            changes.extend(self.check_tracked(t, &mut refreshed)?);
        }

        let mut skipped = Vec::new();
        for rel in wanted {
            // The rules that apply are those of every directory above.
            let mut rules = IgnoreRules::with_defaults();
            let mut above = String::new();
            let parts: Vec<&str> = rel.split('/').collect();
            for part in &parts[..parts.len() - 1] {
                if let Ok(text) = fs::read_to_string(self.root.join(&above).join(".gwignore")) {
                    rules.add_file(&above, &text);
                }
                if !above.is_empty() {
                    above.push('/');
                }
                above.push_str(part);
            }
            if let Ok(text) = fs::read_to_string(self.root.join(&above).join(".gwignore")) {
                rules.add_file(&above, &text);
            }
            let abs = self.root.join(rel);
            match probe(&abs)? {
                Probe::Missing => {}
                Probe::Directory => {
                    if !rules.is_ignored(rel, true) {
                        self.walk_untracked(
                            &abs,
                            rel,
                            &by_path,
                            &mut rules,
                            &mut changes,
                            &mut skipped,
                        )?;
                    }
                }
                Probe::Other => {
                    if !by_path.contains_key(rel) && !rules.is_ignored(rel, false) {
                        skipped.push(rel.to_owned());
                    }
                }
                Probe::File(disk) => {
                    if !by_path.contains_key(rel) && !rules.is_ignored(rel, false) {
                        changes.push(WorkChange::Added {
                            path: rel.to_owned(),
                            blob: hash(&abs, disk.mode)?,
                            mode: disk.mode,
                        });
                    }
                }
            }
        }

        let _ = self.upsert_many(&refreshed);
        changes.sort_by(|a, b| a.path().cmp(b.path()));
        changes.dedup_by(|a, b| a.path() == b.path());
        skipped.sort();
        skipped.dedup();
        Ok(Status {
            base: self.base()?,
            changes,
            skipped,
        })
    }

    /// Compare one tracked file with what is on disk. A file that was touched
    /// but not changed is added to `refreshed` with its new stat.
    pub(crate) fn check_tracked(
        &self,
        t: &TrackedFile,
        refreshed: &mut Vec<TrackedFile>,
    ) -> Result<Option<WorkChange>> {
        let abs = self.root.join(&t.path);
        match probe(&abs)? {
            Probe::Missing | Probe::Directory | Probe::Other => Ok(Some(WorkChange::Deleted {
                path: t.path.clone(),
            })),
            Probe::File(disk) => {
                let racy = t.recorded_ns - t.mtime_ns < RACY_NS;
                let same_stat = disk.size == t.size && disk.mtime_ns == t.mtime_ns && !racy;
                if same_stat && disk.mode == t.mode {
                    return Ok(None);
                }
                let blob = hash(&abs, disk.mode)?;
                if blob == t.blob && disk.mode == t.mode {
                    // Touched but not changed: remember its stat so the next
                    // look is cheap.
                    refreshed.push(TrackedFile {
                        size: disk.size,
                        mtime_ns: disk.mtime_ns,
                        recorded_ns: now_ns(),
                        ..t.clone()
                    });
                    Ok(None)
                } else {
                    Ok(Some(WorkChange::Modified {
                        path: t.path.clone(),
                        blob,
                        mode: disk.mode,
                    }))
                }
            }
        }
    }

    pub(crate) fn walk_untracked(
        &self,
        dir: &Path,
        rel: &str,
        tracked: &HashMap<&str, &TrackedFile>,
        rules: &mut IgnoreRules,
        changes: &mut Vec<WorkChange>,
        skipped: &mut Vec<String>,
    ) -> Result<()> {
        if let Ok(text) = fs::read_to_string(dir.join(".gwignore")) {
            rules.add_file(rel, &text);
        }
        let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            let abs = entry.path();
            match probe(&abs)? {
                Probe::Missing => {}
                Probe::Directory => {
                    if !rules.is_ignored(&path, true) {
                        self.walk_untracked(&abs, &path, tracked, rules, changes, skipped)?;
                    }
                }
                Probe::Other => {
                    if !tracked.contains_key(path.as_str()) && !rules.is_ignored(&path, false) {
                        skipped.push(path);
                    }
                }
                Probe::File(disk) => {
                    if tracked.contains_key(path.as_str()) || rules.is_ignored(&path, false) {
                        continue;
                    }
                    let blob = hash(&abs, disk.mode)?;
                    changes.push(WorkChange::Added {
                        path,
                        blob,
                        mode: disk.mode,
                    });
                }
            }
        }
        Ok(())
    }
}
