//! Binding a Unix socket so that only its user can reach it.
//!
//! A tier behind a socket serves the same objects and operations as any other, so
//! anyone who can connect can read and write as its user. The socket is therefore
//! created mode `0600`, in a directory that group and others cannot enter: a
//! directory that does not exist is made `0700`, and one that does exist with wider
//! permissions, that belongs to another user, or that is a symlink is refused, by the
//! same check `gw` makes before it trusts a socket ([`check_socket_directory`]). A
//! socket file left behind by a process that died is replaced; one that something is
//! still listening on is not.

use std::fs;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use tokio::net::UnixListener;

use crate::{Untrusted, check_socket_directory};

/// Why a socket could not be bound.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The socket's directory could not be created or inspected.
    #[error("cannot use the socket directory {}: {source}", path.display())]
    Directory {
        /// The directory.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// The socket's directory can be entered by other users, so its socket would not
    /// be private.
    #[error(
        "the socket directory {} is accessible to other users; use a directory only you can enter (mode 0700)",
        path.display()
    )]
    InsecureDirectory {
        /// The directory.
        path: PathBuf,
    },
    /// The socket's directory is not one this user alone controls.
    #[error("the socket directory {} cannot be trusted: {reason}", path.display())]
    UntrustedDirectory {
        /// The directory.
        path: PathBuf,
        /// What is wrong with it.
        reason: Untrusted,
    },
    /// Another process is listening on the socket.
    #[error("another process is already listening on {}", path.display())]
    AlreadyRunning {
        /// The socket.
        path: PathBuf,
    },
    /// The socket could not be bound or made private.
    #[error("cannot bind {}: {source}", path.display())]
    Bind {
        /// The socket.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
}

/// Listens on `path`, creating or checking its directory first.
///
/// # Errors
///
/// Returns [`Error::Directory`] when the directory cannot be created or read,
/// [`Error::InsecureDirectory`] or [`Error::UntrustedDirectory`] when it is not the
/// user's alone, [`Error::AlreadyRunning`] when a live process holds the socket, and
/// [`Error::Bind`] when the socket cannot be bound or made private.
pub fn bind(path: &Path) -> Result<UnixListener, Error> {
    prepare(path)?;
    clear_stale(path)?;
    let bind_error = |source| Error::Bind {
        path: path.to_path_buf(),
        source,
    };
    let listener = UnixListener::bind(path).map_err(bind_error)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(bind_error)?;
    Ok(listener)
}

/// Makes the socket's directory if it is missing, as `0700`, and refuses one the user
/// does not control alone. Called before anything is written beside the socket.
///
/// # Errors
///
/// As for [`bind`], but for the bind itself.
pub fn prepare(path: &Path) -> Result<(), Error> {
    let directory = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let error = |source| Error::Directory {
        path: directory.to_path_buf(),
        source,
    };
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
        .map_err(error)?;
    match check_socket_directory(directory) {
        Ok(()) => Ok(()),
        Err(Untrusted::OpenToOthers) => Err(Error::InsecureDirectory {
            path: directory.to_path_buf(),
        }),
        Err(reason) => Err(Error::UntrustedDirectory {
            path: directory.to_path_buf(),
            reason,
        }),
    }
}

/// Removes a socket file nothing is listening on, and refuses one that something is.
/// Anything that is not a socket is left for the bind to refuse.
fn clear_stale(path: &Path) -> Result<(), Error> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if !meta.file_type().is_socket() {
        return Ok(());
    }
    if UnixStream::connect(path).is_ok() {
        return Err(Error::AlreadyRunning {
            path: path.to_path_buf(),
        });
    }
    fs::remove_file(path).map_err(|source| Error::Bind {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(test)]
mod test;
