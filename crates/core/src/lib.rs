//! Core data model: content-addressed objects, changesets, refs, derived data.

pub mod changeset;
pub mod derived;
pub mod encoding;
pub mod id;
pub mod object;
pub mod path;
pub mod refs;
pub mod tree;

pub use changeset::{Change, Changeset, ChangesetError, ChangesetId};
pub use encoding::DecodeError;
pub use object::{BlobId, TreeId};
pub use path::{Name, PathError, RepoPath};
pub use refs::RefName;
pub use tree::{FileMode, Tree, TreeEntry};
