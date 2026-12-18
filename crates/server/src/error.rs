//! The error type for server operations.

use std::error::Error;
use std::fmt;

use graftwood_core::blob::BlobTooLarge;
use graftwood_core::integrity::IntegrityError;
use graftwood_core::{BlobId, ChangesetError, ChangesetId, RefName, TreeId};
use graftwood_store::StoreError;

use crate::tree_ops::ChangeError;

/// Why a server operation could not be carried out.
///
/// Outcomes a caller is expected to handle (a lost race, a merge conflict) are
/// returned as values by the operations that can produce them, not as errors.
#[derive(Debug)]
pub enum ServerError {
    /// The storage layer failed or refused.
    Store(StoreError),
    /// Uploaded content does not hash to the ID the caller claimed.
    IdMismatch { expected: BlobId, actual: BlobId },
    /// A blob is over the configured size limit.
    BlobTooLarge(BlobTooLarge),
    /// An uploaded storage frame is not a valid frame for the claimed ID.
    BadFrame(IntegrityError),
    /// A set of changes cannot be applied to the tree it targets.
    InvalidChange(ChangeError),
    /// A changeset the request refers to does not exist.
    MissingChangeset(ChangesetId),
    /// A tree that something refers to is not in the store, which means the
    /// store is damaged.
    MissingTree(TreeId),
    /// A changeset refers to a blob that has not been uploaded.
    MissingBlob(BlobId),
    /// The fields of a new changeset are inconsistent: a repeated parent or a
    /// path changed twice.
    InvalidChangeset(ChangesetError),
    /// A text field is longer than allowed.
    TooLong {
        what: &'static str,
        limit: usize,
        got: usize,
    },
    /// A gate would not let the ref move, or could not be asked.
    RefGate { refused: bool, reason: String },
    /// Only `main` and `release/*` may be refs.
    RefNotAllowed(RefName),
    /// `main` is permanent and cannot be deleted.
    RefNotDeletable(RefName),
    /// A move would discard history: the new changeset does not descend from
    /// the ref's current value.
    NotFastForward {
        current: ChangesetId,
        new: ChangesetId,
    },
    /// Two histories share more than one best common ancestor (they have
    /// merged each other), so there is no single base to compare against.
    MultipleMergeBases(Vec<ChangesetId>),
    /// A changeset cannot be rebased: it is a root, or it is a merge.
    CannotRebase {
        id: ChangesetId,
        reason: &'static str,
    },
    /// A history cursor was not one this server produced.
    BadCursor,
    /// A search pattern is not valid.
    InvalidPattern(String),
    /// Stored data contradicts itself (for example derived data that points at
    /// a change that is not there). Something is damaged.
    Inconsistent(&'static str),
    /// A request named more items than one call accepts.
    TooMany {
        what: &'static str,
        limit: usize,
        got: usize,
    },
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(err) => write!(f, "{err}"),
            Self::IdMismatch { expected, actual } => {
                write!(f, "content hashes to {actual}, not the claimed {expected}")
            }
            Self::BlobTooLarge(err) => write!(f, "{err}"),
            Self::BadFrame(err) => write!(f, "invalid blob frame: {err}"),
            Self::InvalidChange(err) => write!(f, "invalid change: {err}"),
            Self::MissingChangeset(id) => write!(f, "changeset {id} does not exist"),
            Self::MissingTree(id) => write!(f, "tree {id} is missing from the store"),
            Self::MissingBlob(id) => write!(f, "blob {id} has not been uploaded"),
            Self::InvalidChangeset(err) => write!(f, "invalid changeset: {err}"),
            Self::TooLong { what, limit, got } => {
                write!(f, "{what} is {got} bytes, the limit is {limit}")
            }
            Self::RefGate {
                refused: true,
                reason,
            } => {
                write!(f, "a gate refused this move: {reason}")
            }
            Self::RefGate {
                refused: false,
                reason,
            } => {
                write!(
                    f,
                    "a gate could not be asked, so the ref did not move: {reason}"
                )
            }
            Self::RefNotAllowed(name) => {
                write!(
                    f,
                    "{name} is not an allowed ref: only `main` and `release/*` are"
                )
            }
            Self::RefNotDeletable(name) => write!(f, "the ref {name} cannot be deleted"),
            Self::NotFastForward { current, new } => {
                write!(
                    f,
                    "{new} does not descend from the ref's current value {current}"
                )
            }
            Self::MultipleMergeBases(bases) => {
                write!(f, "the histories have {} merge bases, not one", bases.len())
            }
            Self::CannotRebase { id, reason } => write!(f, "cannot rebase {id}: {reason}"),
            Self::Inconsistent(what) => write!(f, "inconsistent data: {what}"),
            Self::InvalidPattern(why) => write!(f, "{why}"),
            Self::BadCursor => f.write_str("the history cursor is not valid"),
            Self::TooMany { what, limit, got } => {
                write!(f, "{got} {what} in one request, the limit is {limit}")
            }
        }
    }
}

impl Error for ServerError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(err) => Some(err),
            Self::BlobTooLarge(err) => Some(err),
            Self::BadFrame(err) => Some(err),
            Self::InvalidChange(err) => Some(err),
            Self::InvalidChangeset(err) => Some(err),
            _ => None,
        }
    }
}

impl From<StoreError> for ServerError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}

impl From<graftwood_proto::BadCursor> for ServerError {
    fn from(_: graftwood_proto::BadCursor) -> Self {
        Self::BadCursor
    }
}
