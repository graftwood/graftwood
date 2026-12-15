//! Immutable, content-addressed blobs and trees.

/// Content hash of a blob. Hash function is an open decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlobId(pub [u8; 32]);

/// Content hash of a tree (a directory listing).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TreeId(pub [u8; 32]);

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
