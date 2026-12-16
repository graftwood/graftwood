//! Updating a working copy to another changeset (task 5.9, ADR 0037).
//!
//! The server says what differs between the working copy's base and the
//! target. Each difference is then applied to the working copy with the user's
//! own changes in mind:
//!
//! * a file the user did not touch simply becomes the target's version;
//! * a file only the user changed is left alone;
//! * a file both changed is merged line by line, and if the changes overlap
//!   the file gets conflict markers and is recorded as conflicted;
//! * a file one side changed and the other deleted, or both created
//!   differently, is a conflict too, with nothing lost: the user's version
//!   stays where it is.
//!
//! For every conflict the three versions (base, ours, theirs) are kept under
//! `.gw/conflicts`, so a conflict can be resolved by taking either side, or by
//! editing the file and saying it is done. A working copy with unresolved
//! conflicts cannot commit or update again.
//!
//! The base only moves when every file has been dealt with, and dealing with a
//! file is repeatable, so an update that fails halfway (a lost connection, a
//! file in the way) can simply be run again.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use graftwood_core::{ChangesetId, FileMode};
use graftwood_proto::{DiffEntry, FileEntry};

use super::checkout::{remove_file, write_file};
use super::scan::{Probe, WorkChange, now_ns, probe, read_content};
use super::state::{TrackedFile, WorkingCopy};
use super::{Result, WorkError};
use crate::Client;
use crate::cache::DiskCache;
use crate::fetch::{Remote, Selector};
use crate::textmerge::{Merge, has_conflict_markers, merge3};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictKind {
    /// Both changed the same file and the changes overlap.
    BothModified,
    /// The user changed a file the target deleted.
    ModifiedHere,
    /// The user deleted a file the target changed.
    DeletedHere,
    /// Both created the file with different content.
    BothAdded,
    /// Both changed a file that cannot be merged by lines.
    NotText,
}

impl ConflictKind {
    fn name(self) -> &'static str {
        match self {
            Self::BothModified => "both-modified",
            Self::ModifiedHere => "modified-here-deleted-there",
            Self::DeletedHere => "deleted-here-modified-there",
            Self::BothAdded => "both-added",
            Self::NotText => "not-text",
        }
    }

    fn from_name(name: &str) -> Option<Self> {
        [
            Self::BothModified,
            Self::ModifiedHere,
            Self::DeletedHere,
            Self::BothAdded,
            Self::NotText,
        ]
        .into_iter()
        .find(|k| k.name() == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictRecord {
    pub path: String,
    pub kind: ConflictKind,
}

/// What an update did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateOutcome {
    pub from: ChangesetId,
    pub to: ChangesetId,
    /// Files written or removed to match the target.
    pub applied: Vec<String>,
    /// Files with local edits that merged cleanly with the target's.
    pub merged: Vec<String>,
    pub conflicts: Vec<ConflictRecord>,
}

/// How to settle a conflict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// The file has been edited to the wanted result (no markers left).
    Edited,
    /// Keep the user's version, or its absence.
    Ours,
    /// Take the target's version, or its absence.
    Theirs,
}

fn hex(path: &str) -> String {
    path.bytes().map(|b| format!("{b:02x}")).collect()
}

impl WorkingCopy {
    fn conflict_dir(&self, path: &str) -> PathBuf {
        WorkingCopy::state_dir(&self.root)
            .join("conflicts")
            .join(hex(path))
    }

    fn save_conflict(
        &self,
        path: &str,
        kind: ConflictKind,
        base: Option<&[u8]>,
        ours: Option<&[u8]>,
        theirs: Option<(&[u8], FileMode)>,
        ours_mode: Option<FileMode>,
    ) -> Result<()> {
        let dir = self.conflict_dir(path);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("path"), path)?;
        fs::write(dir.join("kind"), kind.name())?;
        if let Some(b) = base {
            fs::write(dir.join("base"), b)?;
        }
        if let Some(o) = ours {
            fs::write(dir.join("ours"), o)?;
            fs::write(
                dir.join("ours-mode"),
                [ours_mode.unwrap_or(FileMode::Regular).tag()],
            )?;
        }
        if let Some((t, mode)) = theirs {
            fs::write(dir.join("theirs"), t)?;
            fs::write(dir.join("theirs-mode"), [mode.tag()])?;
        }
        Ok(())
    }

    /// The conflicts waiting to be resolved, with their kinds.
    pub fn conflict_records(&self) -> Result<Vec<ConflictRecord>> {
        let mut out = Vec::new();
        for path in self.conflicted()? {
            let kind = fs::read_to_string(self.conflict_dir(&path).join("kind"))
                .ok()
                .and_then(|k| ConflictKind::from_name(k.trim()))
                .unwrap_or(ConflictKind::BothModified);
            out.push(ConflictRecord { path, kind });
        }
        Ok(out)
    }

    fn set_conflicted(&self, paths: &[String]) -> Result<()> {
        self.set_meta("conflicts", paths.join("\n").as_bytes())
    }

    /// Settle one conflict.
    pub fn resolve(&mut self, path: &str, how: Resolution) -> Result<()> {
        let mut open = self.conflicted()?;
        if !open.iter().any(|p| p == path) {
            return Err(WorkError::Refused(format!("{path} is not in conflict")));
        }
        let dir = self.conflict_dir(path);
        let side = |name: &str| -> Result<Option<(Vec<u8>, FileMode)>> {
            let Ok(content) = fs::read(dir.join(name)) else {
                return Ok(None);
            };
            let mode = fs::read(dir.join(format!("{name}-mode")))
                .ok()
                .and_then(|b| b.first().copied())
                .and_then(FileMode::from_tag)
                .unwrap_or(FileMode::Regular);
            Ok(Some((content, mode)))
        };
        let put = |this: &mut Self, chosen: Option<(Vec<u8>, FileMode)>| -> Result<()> {
            match chosen {
                Some((content, mode)) => {
                    write_file(&this.root, path, mode, &content)?;
                }
                None => remove_file(&this.root, path)?,
            }
            Ok(())
        };
        match how {
            Resolution::Edited => {
                if let Probe::File(disk) = probe(&self.root.join(path))?
                    && has_conflict_markers(&read_content(&self.root.join(path), disk.mode)?)
                {
                    return Err(WorkError::Refused(format!(
                        "{path} still has conflict markers (<<<<<<<, =======, >>>>>>>); edit them out first"
                    )));
                }
            }
            Resolution::Ours => put(self, side("ours")?)?,
            Resolution::Theirs => put(self, side("theirs")?)?,
        }
        open.retain(|p| p != path);
        self.set_conflicted(&open)?;
        let _ = fs::remove_dir_all(dir);
        Ok(())
    }

    /// Move the working copy to `target`, keeping the user's changes. See the
    /// module documentation.
    pub fn update(
        &mut self,
        client: &mut Client,
        cache: &DiskCache,
        target: &ChangesetId,
    ) -> Result<UpdateOutcome> {
        let repo = self.repo()?;
        let from = self
            .base()?
            .ok_or_else(|| WorkError::Refused("this working copy has no base yet".into()))?;
        if !self.conflicted()?.is_empty() {
            return Err(WorkError::Refused(format!(
                "there are unresolved conflicts in {}; resolve them first",
                self.conflicted()?.join(", ")
            )));
        }
        let selector = self.selector()?;
        let diff = client.diff_changesets(&repo, &from, target)?;
        let new_tree = client.get_root_tree(&repo, target)?.ok_or_else(|| {
            WorkError::Client(crate::ClientError::NotFound(format!(
                "the server has no changeset {target}"
            )))
        })?;
        let status = self.status()?;
        let local: HashMap<&str, &WorkChange> =
            status.changes.iter().map(|c| (c.path(), c)).collect();
        let mut remote = Remote::new(client, cache, repo.clone());

        let mut rows: Vec<TrackedFile> = Vec::new();
        let mut removed_rows: Vec<String> = Vec::new();
        let mut outcome = UpdateOutcome {
            from,
            to: *target,
            applied: vec![],
            merged: vec![],
            conflicts: vec![],
        };

        // A row for a file as the target has it, recorded from the disk.
        let row_for =
            |this: &Self, path: &str, entry: &FileEntry, trust_disk: bool| -> Result<TrackedFile> {
                let (size, mtime_ns) = match (trust_disk, probe(&this.root.join(path))?) {
                    (true, Probe::File(d)) => (d.size, d.mtime_ns),
                    // Content that differs from the row is made visible by a stat
                    // no file can have, so the next status reads the file.
                    _ => (0, -1),
                };
                Ok(TrackedFile {
                    path: path.to_owned(),
                    blob: entry.blob,
                    mode: entry.mode,
                    size,
                    mtime_ns,
                    recorded_ns: now_ns(),
                })
            };

        for entry in &diff {
            let path = entry.path().as_str();
            if !selector.wants_file(path) {
                continue;
            }
            let mine = local.get(path).copied();
            match entry {
                DiffEntry::Added { new, .. } => {
                    let theirs = remote.blob(&new.blob)?;
                    match mine {
                        None if matches!(probe(&self.root.join(path))?, Probe::Missing) => {
                            write_file(&self.root, path, new.mode, theirs.content())?;
                            rows.push(row_for(self, path, new, true)?);
                            outcome.applied.push(path.to_owned());
                        }
                        None | Some(WorkChange::Added { .. }) => {
                            // Something is already there, untracked.
                            let abs = self.root.join(path);
                            let ours = match probe(&abs)? {
                                Probe::File(d) => Some((read_content(&abs, d.mode)?, d.mode)),
                                _ => None,
                            };
                            match ours {
                                Some((content, mode))
                                    if content == theirs.content() && mode == new.mode =>
                                {
                                    rows.push(row_for(self, path, new, true)?);
                                    outcome.applied.push(path.to_owned());
                                }
                                Some((content, mode)) => {
                                    self.save_conflict(
                                        path,
                                        ConflictKind::BothAdded,
                                        None,
                                        Some(&content),
                                        Some((theirs.content(), new.mode)),
                                        Some(mode),
                                    )?;
                                    rows.push(row_for(self, path, new, false)?);
                                    outcome.conflicts.push(ConflictRecord {
                                        path: path.to_owned(),
                                        kind: ConflictKind::BothAdded,
                                    });
                                }
                                None => {
                                    return Err(WorkError::Refused(format!(
                                        "{path} is in the way of a file the update needs to add"
                                    )));
                                }
                            }
                        }
                        Some(other) => {
                            return Err(WorkError::State(format!(
                                "{path} is new in the target but the working copy says {other:?}"
                            )));
                        }
                    }
                }
                DiffEntry::Removed { old, .. } => match mine {
                    None => {
                        remove_file(&self.root, path)?;
                        removed_rows.push(path.to_owned());
                        outcome.applied.push(path.to_owned());
                    }
                    Some(WorkChange::Deleted { .. }) => {
                        removed_rows.push(path.to_owned());
                        outcome.applied.push(path.to_owned());
                    }
                    Some(WorkChange::Modified { mode, .. }) => {
                        let abs = self.root.join(path);
                        let content = read_content(&abs, *mode)?;
                        let base_content = remote.blob(&old.blob)?;
                        self.save_conflict(
                            path,
                            ConflictKind::ModifiedHere,
                            Some(base_content.content()),
                            Some(&content),
                            None,
                            Some(*mode),
                        )?;
                        // The file stays as the user's, and now counts as new.
                        removed_rows.push(path.to_owned());
                        outcome.conflicts.push(ConflictRecord {
                            path: path.to_owned(),
                            kind: ConflictKind::ModifiedHere,
                        });
                    }
                    Some(WorkChange::Added { .. }) => {
                        return Err(WorkError::State(format!(
                            "{path} was deleted in the target but the working copy says it is new"
                        )));
                    }
                },
                DiffEntry::Modified { old, new, .. } => {
                    let theirs = remote.blob(&new.blob)?;
                    match mine {
                        None => {
                            write_file(&self.root, path, new.mode, theirs.content())?;
                            rows.push(row_for(self, path, new, true)?);
                            outcome.applied.push(path.to_owned());
                        }
                        Some(WorkChange::Deleted { .. }) => {
                            let base_content = remote.blob(&old.blob)?;
                            self.save_conflict(
                                path,
                                ConflictKind::DeletedHere,
                                Some(base_content.content()),
                                None,
                                Some((theirs.content(), new.mode)),
                                None,
                            )?;
                            rows.push(row_for(self, path, new, false)?);
                            outcome.conflicts.push(ConflictRecord {
                                path: path.to_owned(),
                                kind: ConflictKind::DeletedHere,
                            });
                        }
                        Some(WorkChange::Modified { blob, mode, .. }) => {
                            let abs = self.root.join(path);
                            let ours = read_content(&abs, *mode)?;
                            if *blob == new.blob && *mode == new.mode {
                                // Already what the target has, e.g. a repeated update.
                                rows.push(row_for(self, path, new, true)?);
                                outcome.applied.push(path.to_owned());
                                continue;
                            }
                            let base_content = remote.blob(&old.blob)?;
                            let unmergeable =
                                [old.mode, *mode, new.mode].contains(&FileMode::Symlink);
                            let merged = if unmergeable {
                                if *blob == old.blob {
                                    Merge::Clean(theirs.content().to_vec())
                                } else {
                                    Merge::NotText
                                }
                            } else {
                                merge3(base_content.content(), &ours, theirs.content())
                            };
                            // The user's mode wins if they changed it.
                            let result_mode = if *mode != old.mode { *mode } else { new.mode };
                            match merged {
                                Merge::Clean(content) => {
                                    write_file(&self.root, path, result_mode, &content)?;
                                    rows.push(row_for(self, path, new, false)?);
                                    outcome.merged.push(path.to_owned());
                                }
                                Merge::Conflicted { content, .. } => {
                                    self.save_conflict(
                                        path,
                                        ConflictKind::BothModified,
                                        Some(base_content.content()),
                                        Some(&ours),
                                        Some((theirs.content(), new.mode)),
                                        Some(*mode),
                                    )?;
                                    write_file(&self.root, path, result_mode, &content)?;
                                    rows.push(row_for(self, path, new, false)?);
                                    outcome.conflicts.push(ConflictRecord {
                                        path: path.to_owned(),
                                        kind: ConflictKind::BothModified,
                                    });
                                }
                                Merge::NotText => {
                                    self.save_conflict(
                                        path,
                                        ConflictKind::NotText,
                                        Some(base_content.content()),
                                        Some(&ours),
                                        Some((theirs.content(), new.mode)),
                                        Some(*mode),
                                    )?;
                                    rows.push(row_for(self, path, new, false)?);
                                    outcome.conflicts.push(ConflictRecord {
                                        path: path.to_owned(),
                                        kind: ConflictKind::NotText,
                                    });
                                }
                            }
                        }
                        Some(WorkChange::Added { .. }) => {
                            return Err(WorkError::State(format!(
                                "{path} exists in the base but the working copy says it is new"
                            )));
                        }
                    }
                }
            }
        }

        let conflicted: Vec<String> = outcome.conflicts.iter().map(|c| c.path.clone()).collect();
        let target_id = *target;
        self.transaction(|tx| {
            for row in &rows {
                tx.upsert(row)?;
            }
            for path in &removed_rows {
                tx.remove(path)?;
            }
            tx.set_meta("base", target_id.as_bytes())?;
            tx.set_meta("base_tree", new_tree.as_bytes())?;
            tx.set_meta("conflicts", conflicted.join("\n").as_bytes())?;
            Ok(())
        })?;
        outcome.applied.sort();
        outcome.merged.sort();
        Ok(outcome)
    }
}
