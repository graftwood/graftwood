//! The engine's error type.

use graftwood_proto::{ObjectId, PathError, RepoPath};

/// What fallible engine calls return.
pub type Result<T> = std::result::Result<T, Error>;

/// Everything that can go wrong in the engine.
///
/// [`Error::code`] gives each failure the stable name a server puts on the
/// wire.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// A path, ref name, or other text was not a valid repository path.
    #[error(transparent)]
    InvalidPath(#[from] PathError),

    /// A change broke one of the rules for changes, such as deleting a file
    /// that is not there.
    #[error("invalid change at {path:?}: {rule}")]
    InvalidChange {
        /// The path the offending change names.
        path: String,
        /// The rule it broke, in words.
        rule: &'static str,
    },

    /// No stored object, or no changeset, has this id.
    #[error("object {0} not found")]
    NotFound(ObjectId),

    /// A lookup named a ref that does not exist.
    #[error("ref {0:?} not found")]
    NoSuchRef(String),

    /// A ref could not be moved because it did not hold the expected value.
    #[error("ref {name:?} conflict: it points at {}", target_text(.current.as_ref()))]
    RefConflict {
        /// The ref that was being moved.
        name: String,
        /// What the ref actually pointed at, if it exists.
        current: Option<ObjectId>,
    },

    /// Stored bytes do not hash to the id they are filed under.
    #[error("object {expected} hashes to {actual}")]
    CorruptObject {
        /// The id the object was asked for or filed under.
        expected: ObjectId,
        /// The id its bytes really hash to.
        actual: ObjectId,
    },

    /// Bytes could not be decoded as the format they claim to be.
    #[error("malformed {what}: {reason}")]
    Malformed {
        /// The format being decoded, such as `tree` or `frame`.
        what: &'static str,
        /// What is wrong with the bytes.
        reason: &'static str,
    },

    /// A path does not exist in the snapshot a changeset records.
    #[error("path {:?} not found in changeset {changeset}", .path.as_str())]
    NoSuchPath {
        /// The changeset whose snapshot was searched.
        changeset: ObjectId,
        /// The path that was not found.
        path: RepoPath,
    },

    /// A request was larger than the engine allows.
    #[error("limit exceeded: at most {limit}")]
    LimitExceeded {
        /// The largest value the engine accepts.
        limit: u64,
    },

    /// One changeset of a chain failed; the inner error says why.
    #[error("changeset {index} of the chain: {source}")]
    InChain {
        /// The position of the failing changeset within the chain.
        index: usize,
        /// The failure itself.
        source: Box<Error>,
    },

    /// A request carried an argument that makes no sense.
    #[error("invalid argument: {reason}")]
    InvalidArgument {
        /// What is wrong with the argument.
        reason: String,
    },

    /// A walk along first parents was asked to stop at a changeset it never
    /// reaches.
    #[error("{until} is not on the first-parent line being walked")]
    NotOnFirstParentLine {
        /// The changeset the walk was supposed to stop at.
        until: ObjectId,
    },

    /// A storage backend failed.
    #[error("storage failed during {operation}: {message}")]
    Storage {
        /// The storage operation that failed.
        operation: &'static str,
        /// The backend's description of the failure.
        message: String,
    },

    /// A store holds data that breaks its own invariants.
    #[error("corrupt store: {reason}")]
    CorruptStore {
        /// Which invariant is broken.
        reason: String,
    },

    /// Replaying changes found paths that cannot be combined automatically.
    #[error("{}", conflict_text(.paths))]
    MergeConflict {
        /// Every path in conflict.
        paths: Vec<RepoPath>,
    },
}

impl Error {
    /// The stable name of this failure, as a server reports it on the wire.
    ///
    /// A chain failure reports the code of the error inside it.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidPath(_) => "InvalidPath",
            Self::InvalidChange { .. } => "InvalidChange",
            Self::NotFound(_) | Self::NoSuchRef(_) | Self::NoSuchPath { .. } => "NotFound",
            Self::RefConflict { .. } => "RefConflict",
            Self::CorruptObject { .. } => "CorruptObject",
            Self::Malformed { .. } => "Malformed",
            Self::LimitExceeded { .. } => "LimitExceeded",
            Self::InChain { source, .. } => source.code(),
            Self::InvalidArgument { .. } => "InvalidArgument",
            Self::NotOnFirstParentLine { .. } => "NotOnFirstParentLine",
            Self::Storage { .. } => "StorageError",
            Self::CorruptStore { .. } => "CorruptStore",
            Self::MergeConflict { .. } => "MergeConflict",
        }
    }
}

fn target_text(current: Option<&ObjectId>) -> String {
    current.map_or_else(|| "nothing".to_owned(), ToString::to_string)
}

fn conflict_text(paths: &[RepoPath]) -> String {
    let list = paths
        .iter()
        .map(RepoPath::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    let verb = if paths.len() == 1 {
        "path conflicts"
    } else {
        "paths conflict"
    };
    format!("{} {verb}: {list}", paths.len())
}

#[cfg(test)]
mod test;
