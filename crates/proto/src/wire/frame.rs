//! Framing: how messages are delimited on a byte stream.
//!
//! A frame is a 4-byte big-endian length followed by that many payload bytes.
//! The length is checked against the connection's limit before any payload is
//! read, and the payload is read in pieces as it arrives, so a peer cannot make
//! the receiver reserve memory it has not sent.

use std::error::Error;
use std::fmt;
use std::io::{self, Read, Write};

/// Size of the length prefix.
pub const HEADER_LEN: usize = 4;

/// How much of a payload is read at a time.
const CHUNK: usize = 64 * 1024;

/// Why a frame could not be read or written.
#[derive(Debug)]
pub enum FrameError {
    /// The peer announced a payload larger than the limit.
    TooLarge {
        len: u64,
        max: usize,
    },
    /// The stream ended inside a frame.
    Truncated,
    /// A payload was too long to describe in a 4-byte length.
    Unrepresentable {
        len: usize,
    },
    Io(io::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge { len, max } => {
                write!(f, "frame of {len} bytes exceeds the limit of {max}")
            }
            Self::Truncated => f.write_str("the stream ended in the middle of a frame"),
            Self::Unrepresentable { len } => write!(f, "a payload of {len} bytes cannot be framed"),
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl Error for FrameError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for FrameError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// The 4-byte prefix for a payload of `len` bytes.
pub fn header(len: usize) -> Result<[u8; HEADER_LEN], FrameError> {
    u32::try_from(len)
        .map(u32::to_be_bytes)
        .map_err(|_| FrameError::Unrepresentable { len })
}

/// Read one frame. `Ok(None)` means the stream ended cleanly between frames.
pub fn read_frame<R: Read>(reader: &mut R, max: usize) -> Result<Option<Vec<u8>>, FrameError> {
    let mut prefix = [0u8; HEADER_LEN];
    let mut filled = 0;
    while filled < HEADER_LEN {
        match reader.read(&mut prefix[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(FrameError::Truncated),
            Ok(n) => filled += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err.into()),
        }
    }
    let len = u64::from(u32::from_be_bytes(prefix));
    if len > max as u64 {
        return Err(FrameError::TooLarge { len, max });
    }

    let len = len as usize;
    let mut payload = Vec::new();
    while payload.len() < len {
        let take = CHUNK.min(len - payload.len());
        let start = payload.len();
        payload.resize(start + take, 0);
        match reader.read_exact(&mut payload[start..]) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(FrameError::Truncated);
            }
            Err(err) => return Err(err.into()),
        }
    }
    Ok(Some(payload))
}

/// Write one frame and flush it.
pub fn write_frame<W: Write>(writer: &mut W, payload: &[u8]) -> Result<(), FrameError> {
    writer.write_all(&header(payload.len())?)?;
    writer.write_all(payload)?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn framed(payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        write_frame(&mut out, payload).unwrap();
        out
    }

    #[test]
    fn frames_round_trip() {
        for payload in [&b""[..], b"x", &[7u8; 70_000], &[0u8; 200_000]] {
            let bytes = framed(payload);
            assert_eq!(bytes.len(), payload.len() + HEADER_LEN);
            let got = read_frame(&mut Cursor::new(bytes), 1 << 20)
                .unwrap()
                .unwrap();
            assert_eq!(got, payload);
        }
    }

    #[test]
    fn the_prefix_is_big_endian() {
        assert_eq!(framed(&[1, 2, 3])[..4], [0, 0, 0, 3]);
        assert_eq!(header(0x0102_0304).unwrap(), [1, 2, 3, 4]);
    }

    #[test]
    fn several_frames_in_a_row_and_a_clean_end() {
        let mut stream = framed(b"one");
        stream.extend(framed(b""));
        stream.extend(framed(b"three"));
        let mut cursor = Cursor::new(stream);
        assert_eq!(read_frame(&mut cursor, 100).unwrap().unwrap(), b"one");
        assert_eq!(read_frame(&mut cursor, 100).unwrap().unwrap(), b"");
        assert_eq!(read_frame(&mut cursor, 100).unwrap().unwrap(), b"three");
        assert!(read_frame(&mut cursor, 100).unwrap().is_none());
    }

    #[test]
    fn an_oversized_frame_is_refused_before_its_body_is_read() {
        // Only the prefix is present. If the reader tried to read or reserve the
        // announced body it would fail differently, or allocate 4 GiB.
        let mut cursor = Cursor::new(u32::MAX.to_be_bytes().to_vec());
        match read_frame(&mut cursor, 1000) {
            Err(FrameError::TooLarge { len, max }) => {
                assert_eq!((len, max), (u64::from(u32::MAX), 1000));
            }
            other => panic!("expected TooLarge, got {other:?}"),
        }
        // Exactly at the limit is fine, one over is not.
        assert!(read_frame(&mut Cursor::new(framed(&[0; 10])), 10).is_ok());
        assert!(matches!(
            read_frame(&mut Cursor::new(framed(&[0; 11])), 10),
            Err(FrameError::TooLarge { .. })
        ));
    }

    #[test]
    fn a_stream_cut_short_is_truncated_not_clean() {
        let bytes = framed(b"hello world");
        for cut in 1..bytes.len() {
            let result = read_frame(&mut Cursor::new(bytes[..cut].to_vec()), 100);
            assert!(
                matches!(result, Err(FrameError::Truncated)),
                "cut at {cut}: {result:?}"
            );
        }
    }

    #[test]
    fn a_claimed_length_without_the_data_does_not_allocate_it() {
        // Claims 100 MB but supplies 10 bytes. Memory used is bounded by what
        // arrived, so this fails quickly as truncated.
        let mut bytes = (100_000_000u32).to_be_bytes().to_vec();
        bytes.extend([0u8; 10]);
        assert!(matches!(
            read_frame(&mut Cursor::new(bytes), 200_000_000),
            Err(FrameError::Truncated)
        ));
    }
}
