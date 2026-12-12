//! The byte formats the engine stores and ships.
//!
//! Three formats live here, and all of them are deterministic, because ids
//! are hashes of the bytes.
//!
//! - **Trees** are a flat run of entries. Each entry is one letter for its
//!   kind, its name, a NUL, and the 32 bytes of the id it points at. Entries
//!   appear in ascending name order, and decoding rejects anything else.
//! - **Changesets** use format version 1: a version byte, then fields in a
//!   fixed order. Integers are big-endian and every string is a 32-bit
//!   length followed by its UTF-8 bytes.
//! - **Frames** carry many objects in one stream. Each frame is an id, a
//!   big-endian 64-bit length, and that many bytes, back to back.
//!
//! None of this touches storage: the functions turn values into bytes and
//! back, and report malformed input as [`crate::Error::Malformed`].

mod changeset;
mod frame;
mod tree;

pub use changeset::{decode_changeset, encode_changeset};
pub use frame::{FrameWriter, decode_frames};
pub use tree::{decode_tree, encode_tree};

#[cfg(test)]
mod test;
