//! Core data model: content-addressed objects, changesets, refs, derived data.

pub mod blob;
pub mod changeset;
pub mod derived;
pub mod encoding;
pub mod frame;
pub mod git;
pub mod glob;
pub mod id;
pub mod integrity;
pub mod linediff;
pub mod log;
pub mod object;
pub mod path;
pub mod refs;
pub mod repo;
pub mod tree;

pub use blob::{Blob, BlobTooLarge, MAX_BLOB_SIZE};
pub use changeset::{Change, Changeset, ChangesetError, ChangesetId};
pub use encoding::DecodeError;
pub use git::{GitOid, GitOidError};

/// The version, commit and build date of this build (task 11.5).
pub const VERSION: &str = env!("GRAFTWOOD_VERSION_STRING");
pub use integrity::{IntegrityError, ObjectKind};
pub use log::LogEntry;
pub use object::{BlobId, TreeId};
pub use path::{Name, PathError, RepoPath};
pub use refs::{RefName, RefUpdate};
pub use repo::{RepoId, RepoIdError};
pub use tree::{FileMode, Tree, TreeEntry};
