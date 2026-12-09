//! Unix sockets for Graftwood's tiers: where the daemon's lives by default, whether a
//! directory can be trusted to hold one, how a server, cache, or daemon binds one so
//! that only its user can reach it, and whether a connection's peer is that user.
//!
//! The daemon, the server, and the cache all listen on Unix sockets and `gw` trusts
//! the daemon's, so there is one implementation of those rules here, and a change to
//! it changes every tier together.

#![cfg(unix)]

mod bind;
mod directory;
mod listen;
mod peer;

pub use bind::{Error, bind, prepare};
pub use directory::{Untrusted, check_socket_directory, default_socket_path};
pub use listen::Listen;
pub use peer::{current_user, is_same_user};
