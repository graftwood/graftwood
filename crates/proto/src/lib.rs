//! The RPC surface. The daemon, cache and server all implement `ObjectService`
//! identically, so a client never needs to know the tier topology.

use graftwood_core::object::Tree;
use graftwood_core::{BlobId, Changeset, ChangesetId, TreeId};

pub trait ObjectService {
    type Error;

    fn get_changeset(&self, id: &ChangesetId) -> Result<Changeset, Self::Error>;
    /// Immutable object fetches: any cache may answer them.
    fn get_tree(&self, id: &TreeId) -> Result<Tree, Self::Error>;
    fn get_blob(&self, id: &BlobId) -> Result<Vec<u8>, Self::Error>;
}
