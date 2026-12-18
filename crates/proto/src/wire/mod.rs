//! The wire protocol (ADR 0020, `docs/wire.md`).
//!
//! A connection carries length-prefixed frames. The client opens with a hello
//! and the server answers with its own. After that the client sends requests
//! and the server sends one reply for each, in order. Everything here is plain
//! data and byte-level encoding: it does no I/O of its own beyond the
//! blocking frame helpers, so the server's async transport and the client's
//! blocking one both build on it.

pub mod codec;
pub mod error;
pub mod frame;
pub mod message;
#[doc(hidden)]
pub mod samples;

pub use codec::{DEPRECATED_VERSIONS, MAGIC, SUPPORTED_VERSIONS, decode_reply, encode_reply};
pub use error::{ErrorCode, WireError};
pub use frame::{FrameError, HEADER_LEN, read_frame, write_frame};
pub use message::{ClientHello, Reply, Request, Response, ServerHello};

#[cfg(test)]
mod tests;
