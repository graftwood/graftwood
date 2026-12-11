//! The rebase rules, applied one change at a time.
//!
//! For a changeset `c` with base `b` (its first parent, or the empty
//! snapshot) replayed onto `o`, each change at path `p` is compared by what
//! `b` and `o` hold there:
//!
//! - equal: **kept**;
//! - `o` already holds what the change would leave: **dropped**;
//! - anything else: **conflict**.
//!
//! A kept `Upsert` must also fit `o`: if `o` holds a file where the path needs
//! a directory, the upsert conflicts unless a kept `Delete` of that file comes
//! with it. Entries are found by walking one path through one root tree, a tree
//! per component, so planning reads only trees on the changed paths and never
//! touches the history between `b` and `o`.

use std::collections::BTreeMap;
use std::sync::Arc;

use graftwood_proto::{Change, CreateChangeset, EntryKind, ObjectId, ObjectKind, RepoPath};

use super::{RebasePlan, Source};
use crate::hash::object_id;
use crate::textmerge;
use crate::{Error, Result};

/// What a snapshot holds at one path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Entry {
    /// No file, and no directory.
    Nothing,
    /// A file, executable, or symlink with this blob.
    File(EntryKind, ObjectId),
    /// A directory with this tree id.
    Dir(ObjectId),
}

/// A path's entry, and the file in the way when the path runs through one.
pub(super) struct Found {
    pub(super) entry: Entry,
    /// The shallowest proper prefix of the path that holds a file, if any.
    blocker: Option<RepoPath>,
}

/// What a change does to its path.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    Kept,
    Dropped,
    Conflict,
}

/// Plans replaying `changeset` onto `onto`.
///
/// # Errors
///
/// Returns [`Error::NotFound`] for an unknown changeset or target, and
/// [`Error::MergeConflict`] listing every conflicting path, in path order.
pub(crate) fn plan_rebase(
    source: &impl Source,
    changeset: ObjectId,
    onto: ObjectId,
) -> Result<RebasePlan> {
    let stored = source.stored(changeset)?;
    let target = source.root_tree(onto)?;
    if stored.parents.first() == Some(&onto) {
        return Ok(RebasePlan::Unchanged(changeset));
    }
    let base = match stored.parents.first() {
        Some(&parent) => Some(source.root_tree(parent)?),
        None => None,
    };
    let replayed = replay(source, &stored.changes, base, target)?;
    if replayed.kept.is_empty() {
        return Ok(RebasePlan::Unchanged(onto));
    }
    let parents = std::iter::once(onto)
        .chain(
            stored
                .parents
                .iter()
                .skip(1)
                .copied()
                .filter(|&p| p != onto),
        )
        .collect();
    let mut metadata: BTreeMap<String, String> = stored.metadata.clone();
    metadata.insert("rebased-from".to_owned(), changeset.to_string());
    let (kept, merged) = replayed.into_parts();
    if let Some(list) = merged_paths(&merged) {
        metadata.insert("merged".to_owned(), list);
    }
    let mut request =
        CreateChangeset::new(parents, kept, stored.author.clone(), stored.message.clone());
    request.metadata = metadata;
    Ok(plan_of(request, merged))
}

/// What survives a replay: the changes to append, in order, and the files
/// among them that were merged by line, with their contents.
/// A merged file's path and its contents.
pub(super) type MergedFile = (RepoPath, Arc<[u8]>);

pub(super) struct Replayed {
    pub(super) kept: Vec<Change>,
    merged: Vec<MergedFile>,
}

impl Replayed {
    /// The kept changes, and the merged files' paths and contents.
    pub(super) fn into_parts(self) -> (Vec<Change>, Vec<MergedFile>) {
        (self.kept, self.merged)
    }
}

/// The plan that appends `request`, storing the merged contents first.
pub(super) fn plan_of(request: CreateChangeset, merged: Vec<MergedFile>) -> RebasePlan {
    if merged.is_empty() {
        RebasePlan::Create(request)
    } else {
        RebasePlan::Merge {
            request,
            blobs: merged.into_iter().map(|(_, bytes)| bytes).collect(),
        }
    }
}

/// The `merged` metadata value: the merged paths, comma separated, cut to
/// 256 bytes with `...` when longer; `None` when nothing was merged.
pub(super) fn merged_paths(merged: &[MergedFile]) -> Option<String> {
    const LIMIT: usize = 256;
    if merged.is_empty() {
        return None;
    }
    let mut list = String::new();
    for (path, _) in merged {
        let piece = if list.is_empty() {
            path.as_str().to_owned()
        } else {
            format!(",{}", path.as_str())
        };
        if list.len() + piece.len() > LIMIT - 3 {
            list.push_str("...");
            break;
        }
        list.push_str(&piece);
    }
    Some(list)
}

/// Replays `changes`, made on the snapshot with root tree `base` (`None` is
/// the empty snapshot), onto the snapshot with root tree `target`, and
/// returns the changes that survive, in order. A path both sides changed
/// that would conflict is merged by line when the text merge can
/// ([`crate::textmerge`]).
///
/// # Errors
///
/// Returns [`Error::MergeConflict`] listing every conflicting path.
pub(super) fn replay(
    source: &impl Source,
    changes: &[Change],
    base: Option<ObjectId>,
    target: ObjectId,
) -> Result<Replayed> {
    let mut fates = Vec::with_capacity(changes.len());
    let mut blockers = Vec::with_capacity(changes.len());
    let mut replacements: Vec<Option<(Change, Arc<[u8]>)>> = Vec::with_capacity(changes.len());
    for change in changes {
        let before = lookup(source, base, change.path())?;
        let now = lookup(source, Some(target), change.path())?;
        let mut replacement = None;
        let fate = if now.entry == before.entry {
            Fate::Kept
        } else if now.entry == leaves(change) {
            Fate::Dropped
        } else {
            match merge_by_line(source, change, &before.entry, &now.entry)? {
                Some(Merge::Same) => Fate::Dropped,
                Some(Merge::New(made)) => {
                    replacement = Some(made);
                    Fate::Kept
                }
                None => Fate::Conflict,
            }
        };
        fates.push(fate);
        blockers.push(now.blocker);
        replacements.push(replacement);
    }
    for (index, change) in changes.iter().enumerate() {
        let Some(blocker) = &blockers[index] else {
            continue;
        };
        if fates[index] == Fate::Kept
            && matches!(change, Change::Upsert { .. })
            && !is_kept_delete(changes, &fates, blocker)
        {
            fates[index] = Fate::Conflict;
        }
    }
    let conflicts: Vec<RepoPath> = changes
        .iter()
        .zip(&fates)
        .filter(|&(_, &fate)| fate == Fate::Conflict)
        .map(|(change, _)| change.path().clone())
        .collect();
    if !conflicts.is_empty() {
        return Err(Error::MergeConflict { paths: conflicts });
    }
    let mut kept = Vec::new();
    let mut merged_files = Vec::new();
    for ((change, fate), replacement) in changes.iter().zip(&fates).zip(replacements) {
        if *fate != Fate::Kept {
            continue;
        }
        match replacement {
            Some((made, bytes)) => {
                merged_files.push((made.path().clone(), bytes));
                kept.push(made);
            }
            None => kept.push(change.clone()),
        }
    }
    Ok(Replayed {
        kept,
        merged: merged_files,
    })
}

/// How a line merge of a both-modified path came out.
enum Merge {
    /// The merge is what the target already holds.
    Same,
    /// The change to make instead, and the merged file.
    New((Change, Arc<[u8]>)),
}

/// Merges the change with what the target holds, by line, when the path is a
/// file on the base, the target, and in the change, all regular or
/// executable, and the text merge succeeds; `None` is a conflict.
fn merge_by_line(
    source: &impl Source,
    change: &Change,
    before: &Entry,
    now: &Entry,
) -> Result<Option<Merge>> {
    let (
        Change::Upsert { path, kind, blob },
        Entry::File(base_kind, base_blob),
        Entry::File(ours_kind, ours_blob),
    ) = (change, before, now)
    else {
        return Ok(None);
    };
    let plain = |kind: &EntryKind| matches!(kind, EntryKind::File | EntryKind::Executable);
    if !(plain(kind) && plain(base_kind) && plain(ours_kind)) {
        return Ok(None);
    }
    // The kind either side changed wins. With two kinds to choose from, both sides cannot
    // have changed it to different values, so there is nothing to conflict.
    let merged_kind = if ours_kind == base_kind {
        *kind
    } else {
        *ours_kind
    };
    let ours = source.blob(*ours_blob)?;
    let merged = textmerge::merge(&source.blob(*base_blob)?, &ours, &source.blob(*blob)?);
    Ok(merged.map(|bytes| {
        if bytes[..] == ours[..] && merged_kind == *ours_kind {
            return Merge::Same;
        }
        let id = object_id(ObjectKind::Blob, &bytes);
        Merge::New((
            Change::Upsert {
                path: path.clone(),
                kind: merged_kind,
                blob: id,
            },
            Arc::from(bytes),
        ))
    }))
}

/// What the change leaves at its path.
fn leaves(change: &Change) -> Entry {
    match change {
        Change::Upsert { kind, blob, .. } => Entry::File(*kind, *blob),
        Change::Delete { .. } => Entry::Nothing,
    }
}

/// Whether `changes` holds a `Delete` of `path` that was kept.
fn is_kept_delete(changes: &[Change], fates: &[Fate], path: &RepoPath) -> bool {
    changes
        .binary_search_by(|change| change.path().cmp(path))
        .is_ok_and(|index| {
            matches!(changes[index], Change::Delete { .. }) && fates[index] == Fate::Kept
        })
}

/// Finds what the snapshot with root tree `root` holds at `path`, reading
/// one tree per component. `None` is the empty snapshot.
pub(super) fn lookup(
    source: &impl Source,
    root: Option<ObjectId>,
    path: &RepoPath,
) -> Result<Found> {
    let nothing = Found {
        entry: Entry::Nothing,
        blocker: None,
    };
    let Some(mut tree) = root else {
        return Ok(nothing);
    };
    let components: Vec<&str> = path.components().collect();
    let mut walked = String::new();
    for (index, component) in components.iter().enumerate() {
        if !walked.is_empty() {
            walked.push('/');
        }
        walked.push_str(component);
        let entries = source.tree(tree)?;
        let Ok(position) = entries.binary_search_by(|entry| entry.name.as_str().cmp(component))
        else {
            return Ok(nothing);
        };
        let found = &entries[position];
        let last = index + 1 == components.len();
        match (found.kind, last) {
            (EntryKind::Tree, true) => {
                return Ok(Found {
                    entry: Entry::Dir(found.id),
                    blocker: None,
                });
            }
            (EntryKind::Tree, false) => tree = found.id,
            (kind, true) => {
                return Ok(Found {
                    entry: Entry::File(kind, found.id),
                    blocker: None,
                });
            }
            (_, false) => {
                return Ok(Found {
                    entry: Entry::Nothing,
                    blocker: Some(RepoPath::new(walked)?),
                });
            }
        }
    }
    Ok(nothing)
}
