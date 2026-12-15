//! Immutable, content-addressed blobs and trees.

pub use crate::id::{BlobId, TreeId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeEntry {
    File { blob: BlobId, executable: bool },
    Dir(TreeId),
}

/// A directory: sorted name -> entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    pub entries: Vec<(String, TreeEntry)>,
}
