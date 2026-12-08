//! Whether the process on the other end of a Unix socket is the same user.
//!
//! The socket's directory keeps other users from connecting, but a directory is checked
//! once and a connection is made later. Checking the peer's user on accept closes that
//! gap: a connection from another user is refused whatever the directory said.

use tokio::net::UnixStream;

use crate::directory::user_id;

/// The id of the user running this process, when it can be worked out.
#[must_use]
pub fn current_user() -> Option<u32> {
    user_id()
}

/// Whether `stream`'s peer runs as this process's user.
///
/// # Errors
///
/// Returns the I/O error when the peer's credentials cannot be read. A caller treats
/// that as a refusal, since an unknown peer is not a trusted one.
pub fn is_same_user(stream: &UnixStream) -> std::io::Result<bool> {
    let peer = stream.peer_cred()?.uid();
    Ok(admits(current_user(), peer))
}

/// Whether a peer running as `peer` may connect to a socket owned by `owner`: only the
/// same user, and nobody when the owner cannot be known.
fn admits(owner: Option<u32>, peer: u32) -> bool {
    owner == Some(peer)
}

#[cfg(test)]
mod test;
