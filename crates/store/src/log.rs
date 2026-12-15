//! The changeset log and the ancestry index built from it.

use graftwood_core::{Changeset, ChangesetId, RepoId};

use crate::error::StoreError;

/// Where a changeset sits in a repository's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogEntry {
    /// Position in the log, starting at 1 and increasing by 1 per changeset.
    pub seq: u64,
    pub id: ChangesetId,
}

/// The result of appending a changeset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Appended {
    pub entry: LogEntry,
    /// False if the changeset was already in the log.
    pub is_new: bool,
}

/// An append-only log of changesets, one per repository.
///
/// A changeset's ID is the hash of its encoding, so appending is idempotent:
/// appending a changeset that is already present returns its existing entry.
/// Parents must be appended before their children, which keeps the log in
/// topological order and lets the ancestry index be maintained as changesets
/// arrive. Appends to one repository are atomic and totally ordered.
pub trait ChangesetLog: Send + Sync {
    fn append(&self, repo: &RepoId, changeset: &Changeset) -> Result<Appended, StoreError>;

    /// The changeset, verified against `id`, or `None` if it is not present.
    fn get(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, StoreError>;

    fn contains(&self, repo: &RepoId, id: &ChangesetId) -> Result<bool, StoreError>;

    /// Up to `limit` entries with `seq` greater than `after_seq`, oldest
    /// first. Pass 0 to start from the beginning. This is how derived data is
    /// backfilled and how replicas catch up.
    fn scan(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<LogEntry>, StoreError>;
}

/// Fast ancestry lookups, kept in step with the changeset log.
pub trait AncestryIndex: Send + Sync {
    /// Generation number: 1 for a changeset with no parents, otherwise one
    /// more than the largest generation among its parents. A changeset is
    /// never an ancestor of anything with a lower or equal generation, which
    /// is what makes merge-base and reachability queries cheap.
    fn generation(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<u64>, StoreError>;

    /// The changeset's parents, in order (the first is the diff base),
    /// without decoding the changeset.
    fn parents(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Option<Vec<ChangesetId>>, StoreError>;
}
