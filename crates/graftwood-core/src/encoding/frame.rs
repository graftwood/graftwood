//! Encoding of a bulk stream of objects.

use graftwood_proto::ObjectId;

use crate::{Error, Result};

fn bad(reason: &'static str) -> Error {
    Error::Malformed {
        what: "frame",
        reason,
    }
}

/// Builds a frame stream one object at a time.
///
/// A frame is the object's id, the length of its bytes as a big-endian `u64`,
/// and the bytes themselves; frames follow one another with nothing in
/// between.
///
/// ```
/// use graftwood_core::{FrameWriter, ObjectId, decode_frames};
///
/// let (first, second) = (ObjectId::from_bytes([0x11; 32]), ObjectId::from_bytes([0x22; 32]));
/// let mut stream = FrameWriter::default();
/// stream.push(first, b"one");
/// stream.push(second, b"");
/// assert_eq!(stream.len(), (32 + 8 + 3) + (32 + 8));
/// let bytes = stream.finish();
/// let frames = decode_frames(&bytes).unwrap();
/// assert_eq!(frames.len(), 2);
/// assert_eq!(frames[0], (first, &b"one"[..]));
/// assert_eq!(frames[1].0, second);
/// ```
#[derive(Debug, Default)]
pub struct FrameWriter {
    out: Vec<u8>,
}

impl FrameWriter {
    /// A writer with nothing in it yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one frame. An empty `bytes` makes a frame of length zero.
    pub fn push(&mut self, id: ObjectId, bytes: &[u8]) {
        self.out.extend_from_slice(id.as_bytes());
        self.out
            .extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        self.out.extend_from_slice(bytes);
    }

    /// How many bytes the stream holds so far.
    #[must_use]
    pub fn len(&self) -> usize {
        self.out.len()
    }

    /// Whether no frame has been pushed.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.out.is_empty()
    }

    /// Hands back the finished stream.
    #[must_use]
    pub fn finish(self) -> Vec<u8> {
        self.out
    }
}

/// Splits a frame stream into its `(id, bytes)` pairs, in order.
///
/// The bodies borrow from `bytes`. The ids are reported as written and are
/// not checked against the bodies; that is up to the caller.
///
/// # Errors
///
/// Returns [`Error::Malformed`] with `what` set to `frame` when the stream is
/// cut short in an id, a length, or a body, or when a length does not fit in
/// `usize`.
pub fn decode_frames(bytes: &[u8]) -> Result<Vec<(ObjectId, &[u8])>> {
    let mut cursor = Cursor { left: bytes };
    let mut frames = Vec::new();
    while !cursor.left.is_empty() {
        let id = cursor.take(ObjectId::LEN).ok_or(bad("truncated id"))?;
        let size = cursor.take(8).ok_or(bad("truncated length"))?;
        let size = u64::from_be_bytes(size.try_into().map_err(|_| bad("truncated length"))?);
        let size = usize::try_from(size).map_err(|_| bad("length out of range"))?;
        let body = cursor.take(size).ok_or(bad("truncated body"))?;
        let mut raw = [0_u8; ObjectId::LEN];
        raw.copy_from_slice(id);
        frames.push((ObjectId::from_bytes(raw), body));
    }
    Ok(frames)
}

/// The part of a stream not yet consumed.
struct Cursor<'a> {
    left: &'a [u8],
}

impl<'a> Cursor<'a> {
    /// Removes and returns the next `count` bytes, or `None` if fewer remain
    /// (in which case nothing is consumed).
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        if self.left.len() < count {
            return None;
        }
        let (head, tail) = self.left.split_at(count);
        self.left = tail;
        Some(head)
    }
}
