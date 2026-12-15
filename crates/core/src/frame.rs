//! Blob storage frames: optional compression around raw content (ADR 0011).
//!
//! A blob's ID is the hash of its raw content, so compression is purely a
//! storage and transfer detail. The same blob may be framed differently by
//! different encoders (or zstd versions) and still has the same ID. Frames are
//! therefore not canonical and are never hashed. Always verify decoded content
//! against the expected [`BlobId`](crate::BlobId) (see `integrity`).
//!
//! Layout, one codec byte then the payload:
//!
//! | Codec | Payload |
//! |---|---|
//! | `0` raw | the content |
//! | `1` zstd | varint raw length, then one zstd frame |
//!
//! Decoding never trusts the declared length: it is checked against
//! [`MAX_BLOB_SIZE`] before any work, and decompression is cut off one byte
//! past it, so a small hostile frame cannot expand into a huge allocation.

use std::error::Error;
use std::fmt;
use std::io::Read;

use crate::blob::{BlobTooLarge, check_size};
use crate::encoding::{DecodeError, Reader, Writer};

/// Codec byte for uncompressed content.
pub const CODEC_RAW: u8 = 0;

/// Codec byte for zstd-compressed content.
pub const CODEC_ZSTD: u8 = 1;

/// Content shorter than this is stored raw, since compressing it saves little.
pub const MIN_COMPRESS_LEN: usize = 64;

const ZSTD_LEVEL: i32 = 3;

/// Why content could not be framed or a frame could not be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The frame had no bytes at all.
    Empty,
    /// The codec byte was not one this version knows.
    UnknownCodec(u8),
    /// The content, or the length the frame declares, is over the size limit.
    TooLarge(BlobTooLarge),
    /// The declared length could not be read.
    BadLength(DecodeError),
    /// The decompressed content was not exactly the declared length.
    LengthMismatch { declared: u64 },
    /// Bytes followed the end of the compressed data.
    TrailingBytes,
    /// The compressor or decompressor reported an error.
    Codec(String),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("frame is empty"),
            Self::UnknownCodec(codec) => write!(f, "unknown codec {codec}"),
            Self::TooLarge(err) => write!(f, "{err}"),
            Self::BadLength(err) => write!(f, "bad declared length: {err}"),
            Self::LengthMismatch { declared } => {
                write!(f, "decompressed size is not the declared {declared} bytes")
            }
            Self::TrailingBytes => f.write_str("bytes follow the compressed data"),
            Self::Codec(message) => write!(f, "codec error: {message}"),
        }
    }
}

impl Error for FrameError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::TooLarge(err) => Some(err),
            Self::BadLength(err) => Some(err),
            _ => None,
        }
    }
}

impl From<BlobTooLarge> for FrameError {
    fn from(err: BlobTooLarge) -> Self {
        Self::TooLarge(err)
    }
}

fn codec_error(err: std::io::Error) -> FrameError {
    FrameError::Codec(err.to_string())
}

/// Frame `content` for storage, compressing it when that makes it smaller.
pub fn encode(content: &[u8]) -> Result<Vec<u8>, FrameError> {
    check_size(content.len() as u64)?;

    if content.len() >= MIN_COMPRESS_LEN {
        let compressed = zstd::bulk::compress(content, ZSTD_LEVEL).map_err(codec_error)?;
        let mut header = Writer::default();
        header.u8(CODEC_ZSTD).varint(content.len() as u64);
        let mut framed = header.finish();
        framed.extend_from_slice(&compressed);
        // Keep the compressed form only if it beats the raw frame.
        if framed.len() <= content.len() {
            return Ok(framed);
        }
    }

    let mut framed = Vec::with_capacity(content.len() + 1);
    framed.push(CODEC_RAW);
    framed.extend_from_slice(content);
    Ok(framed)
}

/// Open a frame and return the raw content.
pub fn decode(frame: &[u8]) -> Result<Vec<u8>, FrameError> {
    let (&codec, payload) = frame.split_first().ok_or(FrameError::Empty)?;
    match codec {
        CODEC_RAW => {
            check_size(payload.len() as u64)?;
            Ok(payload.to_vec())
        }
        CODEC_ZSTD => decode_zstd(payload),
        other => Err(FrameError::UnknownCodec(other)),
    }
}

fn decode_zstd(payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    let mut reader = Reader::new(payload);
    let declared = reader.varint().map_err(FrameError::BadLength)?;
    check_size(declared)?;
    let mut compressed = &payload[payload.len() - reader.remaining()..];

    let decoder = zstd::stream::read::Decoder::with_buffer(&mut compressed)
        .map_err(codec_error)?
        .single_frame();
    // One byte past the declared length is enough to tell it was a lie, and
    // stops a decompression bomb from growing the output.
    let mut limited = decoder.take(declared + 1);
    let mut out = Vec::new();
    limited.read_to_end(&mut out).map_err(codec_error)?;
    drop(limited);

    if out.len() as u64 != declared {
        return Err(FrameError::LengthMismatch { declared });
    }
    if !compressed.is_empty() {
        return Err(FrameError::TrailingBytes);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob::MAX_BLOB_SIZE;

    /// Deterministic, effectively incompressible bytes.
    fn noise(len: usize) -> Vec<u8> {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        (0..len)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect()
    }

    fn compressible(len: usize) -> Vec<u8> {
        b"the quick brown fox jumps over the lazy dog. "
            .iter()
            .copied()
            .cycle()
            .take(len)
            .collect()
    }

    #[test]
    fn short_content_stays_raw() {
        for content in [&b""[..], b"a", &[7u8; MIN_COMPRESS_LEN - 1]] {
            let framed = encode(content).unwrap();
            assert_eq!(framed[0], CODEC_RAW);
            assert_eq!(&framed[1..], content);
            assert_eq!(decode(&framed).unwrap(), content);
        }
    }

    #[test]
    fn compressible_content_is_compressed() {
        let content = compressible(10_000);
        let framed = encode(&content).unwrap();
        assert_eq!(framed[0], CODEC_ZSTD);
        assert!(framed.len() < content.len() / 4, "{}", framed.len());
        assert_eq!(decode(&framed).unwrap(), content);
    }

    #[test]
    fn incompressible_content_stays_raw() {
        let content = noise(4096);
        let framed = encode(&content).unwrap();
        assert_eq!(framed[0], CODEC_RAW);
        assert_eq!(framed.len(), content.len() + 1);
        assert_eq!(decode(&framed).unwrap(), content);
    }

    #[test]
    fn round_trips_assorted_content() {
        let all_bytes: Vec<u8> = (0..=255).cycle().take(5000).collect();
        for content in [
            Vec::new(),
            vec![0u8; 1],
            vec![0u8; 100_000],
            all_bytes,
            compressible(MIN_COMPRESS_LEN),
            compressible(MIN_COMPRESS_LEN + 1),
            noise(MIN_COMPRESS_LEN),
            "日本語のテキスト。".repeat(50).into_bytes(),
        ] {
            let framed = encode(&content).unwrap();
            assert_eq!(decode(&framed).unwrap(), content, "len {}", content.len());
        }
    }

    #[test]
    fn encoding_is_deterministic() {
        let content = compressible(5000);
        assert_eq!(encode(&content).unwrap(), encode(&content).unwrap());
    }

    #[test]
    fn id_does_not_depend_on_the_frame() {
        use crate::id::BlobId;
        let content = compressible(5000);
        let raw_frame = [&[CODEC_RAW][..], &content].concat();
        let zstd_frame = encode(&content).unwrap();
        assert_ne!(raw_frame, zstd_frame);
        assert_eq!(
            BlobId::of(&decode(&raw_frame).unwrap()),
            BlobId::of(&decode(&zstd_frame).unwrap())
        );
    }

    #[test]
    fn rejects_empty_and_unknown_codecs() {
        assert_eq!(decode(&[]), Err(FrameError::Empty));
        assert_eq!(decode(&[2, 1, 2, 3]), Err(FrameError::UnknownCodec(2)));
        assert_eq!(decode(&[255]), Err(FrameError::UnknownCodec(255)));
    }

    #[test]
    fn zstd_frame_needs_a_declared_length() {
        assert!(matches!(
            decode(&[CODEC_ZSTD]),
            Err(FrameError::BadLength(_))
        ));
        assert!(matches!(
            decode(&[CODEC_ZSTD, 0x80]),
            Err(FrameError::BadLength(_))
        ));
    }

    #[test]
    fn declared_length_over_the_limit_is_refused_before_any_work() {
        let mut w = Writer::default();
        w.u8(CODEC_ZSTD).varint(MAX_BLOB_SIZE + 1);
        let framed = w.finish();
        assert_eq!(
            decode(&framed),
            Err(FrameError::TooLarge(BlobTooLarge {
                len: MAX_BLOB_SIZE + 1,
                max: MAX_BLOB_SIZE
            }))
        );
        let mut w = Writer::default();
        w.u8(CODEC_ZSTD).varint(u64::MAX);
        assert!(matches!(decode(&w.finish()), Err(FrameError::TooLarge(_))));
    }

    /// A zstd frame for `content`, with `declared` in the header instead of
    /// the true length.
    fn lying_frame(content: &[u8], declared: u64) -> Vec<u8> {
        let mut w = Writer::default();
        w.u8(CODEC_ZSTD).varint(declared);
        let mut framed = w.finish();
        framed.extend_from_slice(&zstd::bulk::compress(content, 3).unwrap());
        framed
    }

    #[test]
    fn wrong_declared_length_is_rejected() {
        let content = compressible(5000);
        assert!(decode(&lying_frame(&content, 5000)).is_ok());
        for declared in [0, 1, 4999, 5001, 1 << 20] {
            assert_eq!(
                decode(&lying_frame(&content, declared)),
                Err(FrameError::LengthMismatch { declared }),
                "declared {declared}"
            );
        }
    }

    #[test]
    fn decompression_bomb_is_cut_off() {
        // 64 MiB of zeros compresses to a few kilobytes at most.
        let bomb = vec![0u8; 64 << 20];
        let frame = lying_frame(&bomb, 10);
        assert!(frame.len() < 10_000, "{}", frame.len());
        assert_eq!(
            decode(&frame),
            Err(FrameError::LengthMismatch { declared: 10 })
        );
    }

    #[test]
    fn corrupt_and_truncated_zstd_data_is_rejected() {
        let content = compressible(5000);
        let framed = encode(&content).unwrap();
        assert_eq!(framed[0], CODEC_ZSTD);

        for len in 1..framed.len() {
            assert!(decode(&framed[..len]).is_err(), "prefix of {len} bytes");
        }

        // Flipped bytes either fail to decode or decode to different content.
        // zstd frames carry no checksum here, so a frame cannot always tell, and
        // the ID check against the expected hash is what catches the rest.
        for start in 1..framed.len() - 8 {
            let mut flipped = framed.clone();
            for byte in &mut flipped[start..start + 8] {
                *byte ^= 0xff;
            }
            if let Ok(out) = decode(&flipped) {
                assert_ne!(out, content, "corruption at {start} went unnoticed");
            }
        }
    }

    #[test]
    fn trailing_bytes_after_the_compressed_data_are_rejected() {
        let mut framed = encode(&compressible(5000)).unwrap();
        framed.push(0);
        assert_eq!(decode(&framed), Err(FrameError::TrailingBytes));
    }

    #[test]
    fn a_second_zstd_frame_is_not_accepted() {
        let content = compressible(5000);
        let mut framed = encode(&content).unwrap();
        framed.extend_from_slice(&zstd::bulk::compress(b"more", 3).unwrap());
        assert!(decode(&framed).is_err());
    }

    #[test]
    fn empty_zstd_content_with_declared_zero() {
        assert_eq!(decode(&lying_frame(b"", 0)), Ok(Vec::new()));
    }
}
