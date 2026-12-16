//! The working copy: files on disk plus the state that says what they were
//! (tasks 5.4 to 5.9, ADR 0034).
//!
//! A working copy is a directory with a `.gw` directory inside it holding the
//! configuration and a small SQLite database, `state.db`. The database records
//! the changeset the working copy is based on and, for each tracked file, the
//! blob and mode it had there and what the file looked like on disk when it
//! was written or last checked (size and modification time). That is enough to
//! tell what the user changed without keeping a second copy of anything: an
//! unchanged file is recognised by its stat, and only a file whose stat moved
//! is read and hashed.
//!
//! Everything is content-addressed, so "modified" simply means the file's
//! content hashes to a different blob than the base's, whatever its time says.

mod checkout;
mod commit;
mod restore;
mod scan;
mod sparse;
mod state;
mod update;
mod watch;

pub use checkout::checkout;
pub use commit::{CommitSpec, Committed};
pub use scan::{Status, WorkChange};
pub use sparse::{SparseChange, SparseSelector, normalize_sparse};
pub use state::{TrackedFile, WorkingCopy};
pub use update::{ConflictKind, ConflictRecord, Resolution, UpdateOutcome};
pub use watch::{Dirty, WatchedStatus, Watcher};

use std::fmt;
use std::io;

use crate::ClientError;

/// What can go wrong working with a working copy.
#[derive(Debug)]
pub enum WorkError {
    Io(io::Error),
    Db(rusqlite::Error),
    Client(ClientError),
    /// The directory is not a working copy, or its state is unusable.
    State(String),
    /// The request cannot be done to this working copy as it is.
    Refused(String),
}

impl fmt::Display for WorkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "file error: {e}"),
            Self::Db(e) => write!(f, "state database error: {e}"),
            Self::Client(e) => write!(f, "{e}"),
            Self::State(m) | Self::Refused(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for WorkError {}

impl From<io::Error> for WorkError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<rusqlite::Error> for WorkError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

impl From<ClientError> for WorkError {
    fn from(e: ClientError) -> Self {
        Self::Client(e)
    }
}

pub type Result<T> = std::result::Result<T, WorkError>;

#[cfg(test)]
mod tests;
