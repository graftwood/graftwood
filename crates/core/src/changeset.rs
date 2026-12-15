//! A changeset is a write-ahead-log entry holding the files changed relative
//! to its first parent, plus content-addressed pointers to blobs. Unlike a git
//! commit it does not point at a tree.

use crate::object::BlobId;

pub use crate::id::ChangesetId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Upsert {
        path: String,
        blob: BlobId,
        executable: bool,
    },
    Delete {
        path: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changeset {
    /// First parent is the diff base; further parents are merge parents.
    pub parents: Vec<ChangesetId>,
    pub changes: Vec<Change>,
    pub author: String,
    pub message: String,
    pub timestamp_secs: i64,
}
