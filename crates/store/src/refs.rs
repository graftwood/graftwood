//! Refs: the few named pointers (main, release branches) into the log.

use graftwood_core::{ChangesetId, RefName, RepoId};

use crate::error::StoreError;

/// What happened to a compare-and-swap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CasOutcome {
    /// The ref was changed. `seq` is the position of the entry this wrote in
    /// the repository's ref-update log.
    Updated { seq: u64 },
    /// The ref already had the requested value, so nothing was written.
    Unchanged,
    /// The ref did not have the expected value. `current` is what it has.
    Mismatch { current: Option<ChangesetId> },
}

/// One entry in a repository's ref-update log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefUpdate {
    /// Position in the log, starting at 1 and increasing by 1 per update.
    pub seq: u64,
    pub name: RefName,
    /// The value before the update, or `None` if the ref was created.
    pub old: Option<ChangesetId>,
    /// The value after the update, or `None` if the ref was deleted.
    pub new: Option<ChangesetId>,
}

/// Named pointers to changesets, with an append-only log of every change.
///
/// The compare-and-swap is the only way to change a ref, and it is atomic
/// across all callers, threads and processes using the same store. The update
/// log lets subscribers (CI, mirrors) learn that a ref moved by reading
/// forward from the last position they saw.
pub trait RefStore: Send + Sync {
    fn get(&self, repo: &RepoId, name: &RefName) -> Result<Option<ChangesetId>, StoreError>;

    /// Every ref in the repository, sorted by name.
    fn list(&self, repo: &RepoId) -> Result<Vec<(RefName, ChangesetId)>, StoreError>;

    /// Set the ref to `new` if and only if it currently equals `expected`.
    /// `expected: None` means "must not exist" and `new: None` means "delete".
    /// Asking for the value the ref already has, with `expected` matching,
    /// is [`CasOutcome::Unchanged`] and writes no log entry.
    fn compare_and_swap(
        &self,
        repo: &RepoId,
        name: &RefName,
        expected: Option<ChangesetId>,
        new: Option<ChangesetId>,
    ) -> Result<CasOutcome, StoreError>;

    /// Up to `limit` ref updates with `seq` greater than `after_seq`, oldest
    /// first. Pass 0 to start from the beginning.
    fn ref_updates(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<RefUpdate>, StoreError>;
}
