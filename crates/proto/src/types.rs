//! The data types of the graftwood API: what requests carry and what
//! operations return.
//!
//! They live here, not in the server, so that a client can use them without
//! depending on the storage code. The server returns exactly these types, and
//! the wire protocol encodes exactly these types.

use graftwood_core::{
    BlobId, Change, Changeset, ChangesetId, FileMode, LogEntry, RepoPath, TreeEntry, TreeId,
};

/// A file in a tree: what a client needs to check it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileEntry {
    pub blob: BlobId,
    pub mode: FileMode,
}

/// What a client sends to create a changeset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChangeset {
    /// The first parent is the diff base. Further parents are merge parents.
    pub parents: Vec<ChangesetId>,
    /// The paths this changeset touches, relative to the first parent.
    pub changes: Vec<Change>,
    pub author: String,
    pub message: String,
    /// Seconds since the Unix epoch, chosen by the client. It is part of the
    /// changeset's identity, so a client that retries a request must send the
    /// same value.
    pub timestamp_secs: i64,
}

/// The result of creating a changeset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreatedChangeset {
    pub id: ChangesetId,
    /// Position in the repository's changeset log.
    pub seq: u64,
    /// False if an identical changeset already existed.
    pub is_new: bool,
}

/// What one side has at a conflicting path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeEntry {
    File(FileEntry),
    Dir(TreeId),
}

impl From<TreeEntry> for MergeEntry {
    fn from(entry: TreeEntry) -> Self {
        match entry {
            TreeEntry::File { blob, mode } => Self::File(FileEntry { blob, mode }),
            TreeEntry::Dir(tree) => Self::Dir(tree),
        }
    }
}

/// How the sides of a conflict disagree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictKind {
    /// Both sides changed the entry, differently.
    ModifyModify,
    /// One side deleted it and the other changed it.
    DeleteModify,
    /// Both sides created it, differently.
    AddAdd,
    /// The sides disagree about whether it is a file or a directory.
    FileDirectory,
}

/// A path where the two sides cannot be reconciled.
///
/// The path is as deep as the disagreement goes. If one side deleted a
/// directory that the other changed, the conflict is at the directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub path: RepoPath,
    pub base: Option<MergeEntry>,
    pub ours: Option<MergeEntry>,
    pub theirs: Option<MergeEntry>,
}

impl Conflict {
    pub fn kind(&self) -> ConflictKind {
        let is_dir = |e: &Option<MergeEntry>| matches!(e, Some(MergeEntry::Dir(_)));
        match (&self.ours, &self.theirs) {
            (Some(_), Some(_)) if is_dir(&self.ours) != is_dir(&self.theirs) => {
                ConflictKind::FileDirectory
            }
            (Some(_), Some(_)) if self.base.is_none() => ConflictKind::AddAdd,
            (Some(_), Some(_)) => ConflictKind::ModifyModify,
            _ => ConflictKind::DeleteModify,
        }
    }
}

/// How strictly a move is checked against the ref's current value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveMode {
    /// The new changeset must descend from the current value.
    FastForwardOnly,
    /// Any existing changeset is accepted, even one that drops history.
    Force,
}

/// What happened to a ref move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefMove {
    /// The ref was changed. `seq` is its position in the ref-update log.
    Moved { seq: u64 },
    /// The ref already had the requested value. This includes a retry of a
    /// move that had already happened, so retrying is always safe.
    Unchanged,
    /// The ref did not have the expected value. `current` is what it has.
    Mismatch { current: Option<ChangesetId> },
}

/// What landing did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LandOutcome {
    /// The target now points at `tip`. `rebased` changesets were recreated on
    /// top of the target's previous value (zero when the work already sat on
    /// it, which makes the move a plain fast-forward). `attempts` counts how
    /// many times it had to start over, plus one.
    Landed {
        tip: ChangesetId,
        rebased: usize,
        attempts: u32,
    },
    /// The target already contains this work, either because the changesets
    /// are part of its history or because its files already show every one of
    /// their changes. `head` is where the target points. This is also what a
    /// retry of a landing that succeeded reports.
    AlreadyLanded { head: ChangesetId },
    /// The work conflicts with what is on the target. Nothing was moved.
    /// `at` is the changeset of the stack that conflicts.
    Conflicts {
        at: ChangesetId,
        conflicts: Vec<Conflict>,
    },
    /// Other landings kept moving the target faster than this one could
    /// follow. Nothing was moved and trying again is safe.
    Contended { attempts: u32 },
}

/// What rebasing one changeset did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebaseOutcome {
    /// The changeset already sits directly on the new base.
    AlreadyBased,
    /// Its work is already in the new base, either because the changeset is
    /// part of the new base's history or because the new base's files already
    /// show every one of its changes. There is nothing left to replay.
    AlreadyApplied,
    /// The rebased changeset, recorded.
    Rebased(CreatedChangeset),
    /// The work cannot be combined with the new base. Nothing was stored.
    Conflicts(Vec<Conflict>),
}

/// What rebasing a chain of changesets did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StackRebase {
    /// The tip is already part of the new base's history.
    AlreadyIncluded,
    /// Every changeset's work was already in the new base.
    NothingToApply,
    /// The chain now sits on the new base, ending at `tip`. `rebased` is how
    /// many of its changesets had to be recreated (zero when it already sat
    /// there).
    Rebased { tip: ChangesetId, rebased: usize },
    /// A changeset in the chain conflicts with the new base. The changesets
    /// below it were already rebased and remain in the log as unreferenced
    /// work, which is harmless.
    Conflicts {
        at: ChangesetId,
        conflicts: Vec<Conflict>,
    },
}

/// What to merge, and how to record it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeRequest {
    /// The side the merge is made on. It becomes the first parent.
    pub ours: ChangesetId,
    /// The side being brought in. It becomes the second parent.
    pub theirs: ChangesetId,
    pub author: String,
    pub message: String,
    pub timestamp_secs: i64,
}

/// What a merge did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Everything in `theirs` is already in `ours`, so there is nothing to do.
    UpToDate,
    /// `ours` is part of `theirs`'s history, so no merge changeset is needed:
    /// `theirs` already contains everything. Move to it.
    FastForward(ChangesetId),
    /// The merge changeset, recorded.
    Merged(CreatedChangeset),
    /// The sides cannot be combined. Nothing was stored.
    Conflicts(Vec<Conflict>),
}

/// What to revert, where, and how to record it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevertRequest {
    /// The changeset whose effect is to be undone.
    pub target: ChangesetId,
    /// The changeset to build on, usually the current head of a ref. The
    /// revert becomes its child.
    pub onto: ChangesetId,
    pub author: String,
    pub message: String,
    pub timestamp_secs: i64,
}

/// What a revert did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RevertOutcome {
    /// The revert changeset, recorded.
    Reverted(CreatedChangeset),
    /// Nothing to undo: the state at `onto` already looks as it did before the
    /// target, in every path the target touched.
    NothingToRevert,
    /// Something the target changed was changed again since. Nothing was
    /// stored.
    Conflicts(Vec<Conflict>),
}

/// One file that differs between two trees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffEntry {
    Added {
        path: RepoPath,
        new: FileEntry,
    },
    Removed {
        path: RepoPath,
        old: FileEntry,
    },
    /// The content or the mode changed.
    Modified {
        path: RepoPath,
        old: FileEntry,
        new: FileEntry,
    },
}

impl DiffEntry {
    pub fn path(&self) -> &RepoPath {
        match self {
            Self::Added { path, .. } | Self::Removed { path, .. } | Self::Modified { path, .. } => {
                path
            }
        }
    }
}

/// A changeset's differences from the best common ancestor it shares with
/// another changeset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeBaseDiff {
    /// The common ancestor compared against, or `None` if the histories are
    /// unrelated and the comparison is against an empty tree.
    pub base: Option<ChangesetId>,
    pub entries: Vec<DiffEntry>,
}

/// Which ancestors to list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryMode {
    /// Follow only first parents.
    FirstParent,
    /// Every ancestor, newest first.
    All,
}

/// Where to resume a listing. Opaque to callers, who get one from a page and
/// hand it back unchanged. It can be turned into bytes for storage or the
/// wire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryCursor {
    frontier: Vec<ChangesetId>,
}

/// A history cursor was not valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BadCursor;

impl std::fmt::Display for BadCursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the history cursor is not valid")
    }
}

impl std::error::Error for BadCursor {}

impl HistoryCursor {
    /// A cursor that resumes from these changesets.
    pub fn new(frontier: Vec<ChangesetId>) -> Self {
        Self { frontier }
    }

    /// The changesets a listing resumes from.
    pub fn frontier(&self) -> &[ChangesetId] {
        &self.frontier
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.frontier
            .iter()
            .flat_map(|id| id.as_bytes().iter().copied())
            .collect()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, BadCursor> {
        let (chunks, rest) = bytes.as_chunks::<32>();
        if !rest.is_empty() || chunks.is_empty() {
            return Err(BadCursor);
        }
        Ok(Self {
            frontier: chunks.iter().map(|c| ChangesetId::from_bytes(*c)).collect(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: ChangesetId,
    pub changeset: Changeset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryPage {
    pub entries: Vec<HistoryEntry>,
    /// Where to continue, or `None` when the listing is complete.
    pub next: Option<HistoryCursor>,
}

/// A page of unlanded changesets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnlandedPage {
    /// Unlanded changesets in log order.
    pub entries: Vec<LogEntry>,
    /// The last log position this call looked at. Pass it as `after_seq` to
    /// continue. A call stops early once it has `limit` results or has looked
    /// at as many entries as the server allows, so a page may hold fewer than
    /// `limit` entries and still not be the last.
    pub scanned_to: u64,
    /// Whether the end of the log was reached.
    pub complete: bool,
}

// ---------------------------------------------------------------------------
// Queries added in protocol version 2 (ADR 0029)

/// Where to resume a path-history listing: the next changeset to look at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathHistoryCursor(pub ChangesetId);

impl PathHistoryCursor {
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.as_bytes().to_vec()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, BadCursor> {
        let raw: [u8; 32] = bytes.try_into().map_err(|_| BadCursor)?;
        Ok(Self(ChangesetId::from_bytes(raw)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathHistoryEntry {
    pub id: ChangesetId,
    pub changeset: Changeset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathHistoryPage {
    /// Changesets that touched the path, newest first.
    pub entries: Vec<PathHistoryEntry>,
    /// Where to continue, or `None` when history is exhausted. A page can be
    /// empty with a cursor: the call reached its scan limit without finding
    /// anything yet.
    pub next: Option<PathHistoryCursor>,
    /// How many changesets the call examined one by one (stretches skipped by
    /// the index are not counted).
    pub scanned: u64,
}

/// A run of consecutive lines with one origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    /// The changeset that introduced these lines.
    pub origin: ChangesetId,
    /// The line (counting from 0) in the origin's version of the file where
    /// the run starts.
    pub origin_line: u32,
    pub len: u32,
}

/// Blame of one version of one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileBlame {
    /// The runs, in file order. Their lengths add up to the number of lines.
    Lines(Vec<Run>),
    /// More bytes or lines than blame will track.
    TooLarge,
    /// Not text.
    Binary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyKind {
    /// The source was deleted by the same changeset.
    Rename,
    /// The source still exists.
    Copy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyRecord {
    pub destination: RepoPath,
    pub source: RepoPath,
    pub kind: CopyKind,
    /// 100 for identical content, otherwise the share of lines in common.
    pub similarity: u8,
}

/// Where to resume a path search: the first entry to look at, as a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchCursor(pub RepoPath);

impl SearchCursor {
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.as_str().as_bytes().to_vec()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, BadCursor> {
        let text = std::str::from_utf8(bytes).map_err(|_| BadCursor)?;
        RepoPath::new(text).map(Self).map_err(|_| BadCursor)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPage {
    pub files: Vec<(RepoPath, FileEntry)>,
    /// Where to continue, or `None` when the tree is exhausted. A page can be
    /// empty with a cursor: the call reached its scan limit first.
    pub next: Option<SearchCursor>,
    /// Tree entries visited, files and directories.
    pub scanned: u64,
}
