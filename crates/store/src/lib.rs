//! Storage abstractions. Scion uses a distributed database for the changeset
//! log and refs, and cloud blob storage for content.

use graftwood_core::{BlobId, Changeset, ChangesetId, RefName};

pub trait BlobStore {
    fn get(&self, id: &BlobId) -> Option<Vec<u8>>;
    fn put(&mut self, id: BlobId, data: Vec<u8>);
}

pub trait ChangesetLog {
    fn get(&self, id: &ChangesetId) -> Option<Changeset>;
    fn append(&mut self, id: ChangesetId, changeset: Changeset);
}

pub trait RefStore {
    fn get(&self, name: &RefName) -> Option<ChangesetId>;
    /// Compare-and-swap. Returns false if `expected` did not match.
    fn compare_and_swap(
        &mut self,
        name: &RefName,
        expected: Option<ChangesetId>,
        new: ChangesetId,
    ) -> bool;
}
