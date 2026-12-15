//! The RPC surface. The daemon, cache and server all implement `ObjectService`
//! identically, so a client never needs to know the tier topology (ADR 0002).
//!
//! Every method names the repository (ADR 0004). Objects are immutable and
//! content-addressed, so any tier may answer from a cache, and a client can
//! check what it gets against the ID it asked for. A missing object is
//! `Ok(None)`: an expected answer, not a failure.

pub mod types;
pub mod wire;

pub use types::*;

use graftwood_core::{Blob, BlobId, Changeset, ChangesetId, RepoId, Tree, TreeId};

/// Fetching immutable objects.
///
/// A checkout is a walk over this interface alone: take the changeset, ask
/// for its root tree, then fetch trees and blobs as needed. A client that
/// wants only part of the repository fetches only the trees on the paths it
/// cares about.
pub trait ObjectService {
    type Error;

    /// The changeset, or `None` if there is none with that ID.
    fn get_changeset(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Option<Changeset>, Self::Error>;

    /// The root tree of the repository as it is after a changeset, or `None`
    /// if there is no such changeset. This is where a checkout starts. The
    /// answer never changes for a given changeset, so it can be cached.
    fn get_root_tree(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<TreeId>, Self::Error>;

    /// A tree, or `None` if the repository has no such tree.
    fn get_tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, Self::Error>;

    /// File content, or `None` if the repository has no such blob.
    fn get_blob(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Blob>, Self::Error>;
}
