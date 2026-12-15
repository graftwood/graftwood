//! The error type for server operations.

use std::error::Error;
use std::fmt;

use graftwood_core::BlobId;
use graftwood_core::blob::BlobTooLarge;
use graftwood_core::integrity::IntegrityError;
use graftwood_store::StoreError;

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
            _ => None,
        }
    }
}

impl From<StoreError> for ServerError {
    fn from(err: StoreError) -> Self {
        Self::Store(err)
    }
}
