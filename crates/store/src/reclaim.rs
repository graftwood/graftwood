//! What garbage collection needs from a store (task 8.4, ADR 0055).
//!
//! Everything in graftwood is content-addressed and append-only, so nothing
//! is ever overwritten, but objects can become unreferenced: blobs uploaded
//! and never used, trees and blobs of changesets that were created and never
//! landed. These calls let the server list what exists, with the time it was
//! last written (so work in progress is never swept), and remove what it has
//! proven unreferenced.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use graftwood_core::{ChangesetId, LogEntry, RepoId, TreeId};

use crate::StoreError;

/// Seconds since the Unix epoch.
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Listing and removing what has become unreferenced.
pub trait Reclaim: Send + Sync {
    /// Up to `limit` changesets with `seq` greater than `after_seq`, oldest
    /// first, each with the time (Unix seconds) it was first appended.
    fn changeset_ages(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<(LogEntry, u64)>, StoreError>;

    /// Remove changesets from the log, with their ancestry and derived data,
    /// and return how many were removed. The caller guarantees that nothing
    /// refers to them: no ref, no ref update, no child.
    fn delete_changesets(&self, repo: &RepoId, ids: &[ChangesetId]) -> Result<u64, StoreError>;

    /// Up to `limit` trees with IDs after `after`, in ID order, each with the
    /// time it was last stored (storing a tree that exists renews it).
    fn list_trees(
        &self,
        repo: &RepoId,
        after: Option<&TreeId>,
        limit: usize,
    ) -> Result<Vec<(TreeId, u64)>, StoreError>;

    /// Remove trees, and return how many were removed.
    fn delete_trees(&self, repo: &RepoId, ids: &[TreeId]) -> Result<u64, StoreError>;
}

impl<T: Reclaim + ?Sized> Reclaim for Arc<T> {
    fn changeset_ages(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<(LogEntry, u64)>, StoreError> {
        (**self).changeset_ages(repo, after_seq, limit)
    }

    fn delete_changesets(&self, repo: &RepoId, ids: &[ChangesetId]) -> Result<u64, StoreError> {
        (**self).delete_changesets(repo, ids)
    }

    fn list_trees(
        &self,
        repo: &RepoId,
        after: Option<&TreeId>,
        limit: usize,
    ) -> Result<Vec<(TreeId, u64)>, StoreError> {
        (**self).list_trees(repo, after, limit)
    }

    fn delete_trees(&self, repo: &RepoId, ids: &[TreeId]) -> Result<u64, StoreError> {
        (**self).delete_trees(repo, ids)
    }
}
