//! The protocol version and the rule for binding a client to a server.

/// The protocol version this crate speaks, as `(major, minor)`.
///
/// A major bump breaks compatibility; a minor bump only adds to the protocol.
pub const PROTOCOL_VERSION: (u32, u32) = (1, 8);

/// Whether a client speaking [`PROTOCOL_VERSION`] can bind to `server`.
///
/// The majors must be equal, and the server's minor must be at least the
/// client's, since a newer server still understands everything older.
///
/// ```
/// use graftwood_proto::{PROTOCOL_VERSION, is_compatible};
///
/// let same = is_compatible(PROTOCOL_VERSION);
/// assert!(same);
/// assert!(!is_compatible((PROTOCOL_VERSION.0 + 1, 0)));
/// ```
#[must_use]
pub fn is_compatible(server: (u32, u32)) -> bool {
    can_bind(PROTOCOL_VERSION, server)
}

fn can_bind(client: (u32, u32), server: (u32, u32)) -> bool {
    client.0 == server.0 && server.1 >= client.1
}

#[cfg(test)]
mod test;
