//! What can go wrong while reading a git repository.

use std::error::Error;
use std::fmt;
use std::io;

use graftwood_store::GitOid;

/// A failure reading a git repository.
#[derive(Debug)]
pub enum GitError {
    /// The filesystem or a child process failed.
    Io(io::Error),
    /// `git` itself failed: the path is not a repository, or the command did.
    Git(String),
    /// `git` printed something this reader did not understand.
    Protocol(String),
    /// A path or entry the changeset model cannot hold (ADR 0069).
    Unrepresentable {
        /// The path as git named it, lossily decoded for display.
        path: String,
        /// What about it the model cannot hold.
        reason: String,
    },
    /// A blob is larger than the server accepts.
    BlobTooLarge { oid: GitOid, size: u64, limit: u64 },
    /// A parent commit has not been imported, so the child cannot be created.
    MissingParent(GitOid),
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "reading the git repository: {err}"),
            Self::Git(message) => write!(f, "git: {message}"),
            Self::Protocol(message) => write!(f, "unexpected git output: {message}"),
            Self::Unrepresentable { path, reason } => {
                write!(f, "cannot import {path:?}: {reason}")
            }
            Self::BlobTooLarge { oid, size, limit } => write!(
                f,
                "blob {oid} is {size} bytes, larger than the {limit}-byte limit"
            ),
            Self::MissingParent(oid) => {
                write!(f, "parent commit {oid} has not been imported")
            }
        }
    }
}

impl Error for GitError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for GitError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}
