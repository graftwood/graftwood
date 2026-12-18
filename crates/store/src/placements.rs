//! Where objects have been put, so access control can answer "may this caller
//! read this tree or blob?" from an ID alone (ADR 0048).

use graftwood_core::RepoId;

use crate::StoreError;

/// What kind of object a placement is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ObjectKind {
    Blob,
    Tree,
}

impl ObjectKind {
    pub fn code(self) -> i64 {
        match self {
            ObjectKind::Blob => 0,
            ObjectKind::Tree => 1,
        }
    }
}

/// An object (by its ID) was put at a path: a file's path for a blob, a
/// directory's for a tree (the empty string for the root).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    pub kind: ObjectKind,
    pub id: [u8; 32],
    pub path: String,
}

/// Every place an object has been put. Recording is idempotent, and a record
/// is never removed: that an object was once at a path is what gives a reader
/// of that path the right to the bytes.
pub trait PlacementStore: Send + Sync {
    /// Record placements, all or none.
    fn add_placements(&self, repo: &RepoId, placements: &[Placement]) -> Result<(), StoreError>;

    /// The paths an object was put at, in no particular order.
    fn placements(
        &self,
        repo: &RepoId,
        kind: ObjectKind,
        id: &[u8; 32],
    ) -> Result<Vec<String>, StoreError>;
}
