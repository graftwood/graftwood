//! The error type shared by every store trait.

use std::error::Error;
use std::fmt;

use graftwood_core::ChangesetId;
use graftwood_core::integrity::IntegrityError;

use crate::gitmap::GitOid;

/// Why a store operation failed.
///
/// Expected outcomes are not errors: a missing object is `Ok(None)` and a lost
/// compare-and-swap is `CasOutcome::Mismatch`. An error means the operation
/// could not be carried out as asked.
#[derive(Debug)]
pub enum StoreError {
    /// A changeset named a parent that is not in the log. Parents must be
    /// appended first, so the log is always in topological order.
    MissingParent(ChangesetId),
    /// Data failed an integrity check: bytes handed in, or bytes read back,
    /// did not match the ID they were stored under.
    Integrity(IntegrityError),
    /// A derived-data kind name was not valid (see `validate_derived_kind`).
    InvalidDerivedKind(String),
    /// A git commit was already mapped to a different changeset, so recording
    /// this one would make the same commit mean two histories.
    GitMappingConflict { git: GitOid, existing: ChangesetId },
    /// The backend itself failed: I/O, the database, or the network.
    Backend(Box<dyn Error + Send + Sync>),
}

impl StoreError {
    /// Wrap a backend failure.
    pub fn backend(err: impl Error + Send + Sync + 'static) -> Self {
        Self::Backend(Box::new(err))
    }

    /// Wrap a backend failure that is only a message.
    pub fn backend_msg(message: impl Into<String>) -> Self {
        Self::Backend(message.into().into())
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingParent(id) => write!(f, "parent changeset {id} is not in the log"),
            Self::Integrity(err) => write!(f, "integrity check failed: {err}"),
            Self::InvalidDerivedKind(kind) => write!(f, "invalid derived-data kind {kind:?}"),
            Self::GitMappingConflict { git, existing } => write!(
                f,
                "git commit {git} is already mapped to changeset {existing}"
            ),
            Self::Backend(err) => write!(f, "storage backend error: {err}"),
        }
    }
}

impl Error for StoreError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Integrity(err) => Some(err),
            Self::Backend(err) => Some(err.as_ref()),
            _ => None,
        }
    }
}

impl From<IntegrityError> for StoreError {
    fn from(err: IntegrityError) -> Self {
        Self::Integrity(err)
    }
}
