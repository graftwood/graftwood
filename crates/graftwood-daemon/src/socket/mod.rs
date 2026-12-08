//! Binding the daemon's Unix socket so that only its user can reach it.
//!
//! The rules (mode `0600`, a directory only the user can enter, a stale socket replaced
//! and a live one refused) are `graftwood-listen`'s, shared with the server and the
//! cache; this module only maps its errors to the daemon's.

use std::path::Path;

use tokio::net::UnixListener;

use crate::{Error, Result};

/// Listens on `path`, creating or checking its directory first.
///
/// # Errors
///
/// As for [`graftwood_listen::bind`].
pub(crate) fn listen(path: &Path) -> Result<UnixListener> {
    graftwood_listen::bind(path).map_err(Error::from)
}

/// Makes the socket's directory if it is missing, and refuses one the user does not
/// control alone. The daemon calls it before it writes anything, since its store lives
/// beside the socket by default.
///
/// # Errors
///
/// As for [`graftwood_listen::prepare`].
pub(crate) fn prepare(path: &Path) -> Result<()> {
    graftwood_listen::prepare(path).map_err(Error::from)
}
