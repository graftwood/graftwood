//! Errors as they cross the wire.

use std::error::Error;
use std::fmt;

/// What kind of failure a reply reports. The codes are part of the protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    /// The server failed in a way the client cannot fix. Details are in the
    /// server's log, not the reply.
    Internal,
    /// The request was malformed, or not one this server understands.
    BadRequest,
    /// Uploaded content does not hash to the claimed ID.
    IdMismatch,
    /// A blob or a frame is over a size limit.
    TooLarge,
    /// A changeset refers to a blob that was not uploaded. The reply's `id` is
    /// the blob.
    MissingBlob,
    /// A changeset the request names does not exist. The reply's `id` is it.
    MissingChangeset,
    /// The changes do not apply to the tree they target.
    InvalidChange,
    /// The fields of a new changeset are inconsistent.
    InvalidChangeset,
    /// Only `main` and `release/*` may be refs.
    RefNotAllowed,
    /// `main` cannot be deleted.
    RefNotDeletable,
    /// A ref move would discard history.
    NotFastForward,
    /// The histories have several merge bases.
    MultipleMergeBases,
    /// A changeset cannot be rebased (a root, or a merge).
    CannotRebase,
    /// A history cursor was not valid.
    BadCursor,
    /// A request exceeded a configured limit (too many items, too long a field).
    LimitExceeded,
    /// Authentication failed or is required.
    Unauthorized,
    /// No protocol version in common.
    UnsupportedVersion,
    /// The server is shutting down or is at capacity. Retrying later is safe.
    Unavailable,
    /// Authenticated, but not permitted to do this (ADR 0048).
    Forbidden,
    /// The caller is over a rate limit or quota (ADR 0054). Retrying after a
    /// pause is safe; the message says how long.
    RateLimited,
    /// A git commit was already mapped to a different changeset (ADR 0068).
    GitMappingConflict,
    /// A code this version does not know. Treat it like `Internal`.
    Other(u8),
}

impl ErrorCode {
    pub fn to_u8(self) -> u8 {
        match self {
            Self::Internal => 1,
            Self::BadRequest => 2,
            Self::IdMismatch => 3,
            Self::TooLarge => 4,
            Self::MissingBlob => 5,
            Self::MissingChangeset => 6,
            Self::InvalidChange => 7,
            Self::InvalidChangeset => 8,
            Self::RefNotAllowed => 9,
            Self::RefNotDeletable => 10,
            Self::NotFastForward => 11,
            Self::MultipleMergeBases => 12,
            Self::CannotRebase => 13,
            Self::BadCursor => 14,
            Self::LimitExceeded => 15,
            Self::Unauthorized => 16,
            Self::UnsupportedVersion => 17,
            Self::Unavailable => 18,
            Self::Forbidden => 19,
            Self::RateLimited => 20,
            Self::GitMappingConflict => 21,
            Self::Other(code) => code,
        }
    }

    pub fn from_u8(code: u8) -> Self {
        match code {
            1 => Self::Internal,
            2 => Self::BadRequest,
            3 => Self::IdMismatch,
            4 => Self::TooLarge,
            5 => Self::MissingBlob,
            6 => Self::MissingChangeset,
            7 => Self::InvalidChange,
            8 => Self::InvalidChangeset,
            9 => Self::RefNotAllowed,
            10 => Self::RefNotDeletable,
            11 => Self::NotFastForward,
            12 => Self::MultipleMergeBases,
            13 => Self::CannotRebase,
            14 => Self::BadCursor,
            15 => Self::LimitExceeded,
            16 => Self::Unauthorized,
            17 => Self::UnsupportedVersion,
            18 => Self::Unavailable,
            19 => Self::Forbidden,
            20 => Self::RateLimited,
            21 => Self::GitMappingConflict,
            other => Self::Other(other),
        }
    }
}

/// A failure reported in a reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireError {
    pub code: ErrorCode,
    /// A human-readable description. Not for programs to parse.
    pub message: String,
    /// The object the error is about, when the code names one.
    pub id: Option<[u8; 32]>,
}

impl WireError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            id: None,
        }
    }

    pub fn with_id(mut self, id: [u8; 32]) -> Self {
        self.id = Some(id);
        self
    }
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({:?})", self.message, self.code)
    }
}

impl Error for WireError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip_and_unknown_ones_survive() {
        for code in 1..=19u8 {
            assert_eq!(ErrorCode::from_u8(code).to_u8(), code);
            assert!(!matches!(ErrorCode::from_u8(code), ErrorCode::Other(_)));
        }
        assert_eq!(ErrorCode::from_u8(0), ErrorCode::Other(0));
        assert_eq!(ErrorCode::from_u8(200), ErrorCode::Other(200));
        assert_eq!(ErrorCode::from_u8(200).to_u8(), 200);
    }
}
