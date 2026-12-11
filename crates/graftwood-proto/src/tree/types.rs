//! Definitions for tree entries.

use serde::{Deserialize, Serialize};

use crate::ObjectId;

/// What a tree entry is.
///
/// For the first three kinds the entry's id names a blob (for a symlink, a
/// blob holding the link target); for [`EntryKind::Tree`] it names a tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    /// A regular file.
    File,
    /// A regular file with the executable bit set.
    Executable,
    /// A symbolic link.
    Symlink,
    /// A subdirectory.
    Tree,
}

/// One named child of a tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TreeEntry {
    /// The entry's name: one path component, never repeated inside the same tree.
    pub name: String,
    /// What the entry is.
    pub kind: EntryKind,
    /// The object the entry points at.
    pub id: ObjectId,
}

impl TreeEntry {
    /// Creates an entry from a name, a kind and the id it points at.
    #[must_use]
    pub fn new(name: impl Into<String>, kind: EntryKind, id: ObjectId) -> Self {
        Self {
            name: name.into(),
            kind,
            id,
        }
    }
}
