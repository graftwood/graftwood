//! Storage for tree objects.
//!
//! A changeset records only what changed, so the full directory tree at a
//! changeset is rebuilt by applying changes (see the server's materialization)
//! and the trees it produces are stored here, content-addressed, so unchanged
//! subtrees are shared between changesets and fetched by ID.

use graftwood_core::{RepoId, Tree, TreeId};

use crate::StoreError;

/// Trees keyed by repository and tree ID. Writes are idempotent, since a
/// tree's ID is the hash of its canonical encoding. Reads are verified against
/// the ID, so damaged storage is reported and never returned.
pub trait TreeStore: Send + Sync {
    /// Store a tree and return its ID. Storing a tree that exists is a no-op.
    fn put_tree(&self, repo: &RepoId, tree: &Tree) -> Result<TreeId, StoreError>;

    /// The tree, or `None` if it is not present.
    fn get_tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, StoreError>;

    fn contains_tree(&self, repo: &RepoId, id: &TreeId) -> Result<bool, StoreError>;
}
