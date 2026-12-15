//! Canonical binary encoding primitives (ADR 0005).
//!
//! Hashed objects are encoded by hand with these primitives instead of a
//! serialization library, so an object's bytes, and therefore its ID, never
//! depend on a dependency's version. The full format is specified in
//! `docs/encoding.md`.
//!
//! "Canonical" means every value has exactly one valid encoding. The
//! [`Reader`] enforces that: it rejects non-minimal varints, trailing bytes and
//! (in the object decoders) unsorted or duplicate entries, so decoding then
//! re-encoding always reproduces the input bytes.

use std::error::Error;
use std::fmt;

use crate::id::ID_LEN;
use crate::path::PathError;

/// Kind byte of an encoded tree.
pub const KIND_TREE: u8 = 1;

/// Kind byte of an encoded changeset.
pub const KIND_CHANGESET: u8 = 2;

/// Format version written into every encoded object.
pub const FORMAT_VERSION: u8 = 1;

/// Why bytes could not be decoded into an object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The input ended in the middle of a value.
    UnexpectedEof,
    /// A varint used more bytes than needed.
    NonCanonicalVarint,
    /// A varint did not fit in 64 bits.
    VarintOverflow,
    /// Bytes remained after the object ended.
    TrailingBytes { extra: usize },
    /// The kind byte was not the expected one.
    WrongKind { expected: u8, found: u8 },
    /// The format version is not supported.
    UnsupportedVersion { found: u8 },
    /// A string was not valid UTF-8.
    InvalidUtf8,
    /// A path or name broke the path rules.
    InvalidPath(PathError),
    /// A tag byte had no meaning for the field it appeared in.
    UnknownTag { field: &'static str, tag: u8 },
    /// Entries were not in strictly ascending order, or were duplicated.
    NotCanonicalOrder { field: &'static str },
    /// A value was well formed but not allowed.
    InvalidValue { field: &'static str },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEof => f.write_str("input ended unexpectedly"),
            Self::NonCanonicalVarint => f.write_str("varint is not minimally encoded"),
            Self::VarintOverflow => f.write_str("varint does not fit in 64 bits"),
            Self::TrailingBytes { extra } => write!(f, "{extra} unexpected trailing bytes"),
            Self::WrongKind { expected, found } => {
                write!(f, "expected object kind {expected}, found {found}")
            }
            Self::UnsupportedVersion { found } => {
                write!(f, "unsupported format version {found}")
            }
            Self::InvalidUtf8 => f.write_str("string is not valid UTF-8"),
            Self::InvalidPath(err) => write!(f, "invalid path: {err}"),
            Self::UnknownTag { field, tag } => write!(f, "unknown {field} tag {tag}"),
            Self::NotCanonicalOrder { field } => {
                write!(f, "{field} are not in strictly ascending order")
            }
            Self::InvalidValue { field } => write!(f, "invalid {field}"),
        }
    }
}

impl Error for DecodeError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::InvalidPath(err) => Some(err),
            _ => None,
        }
    }
}

impl From<PathError> for DecodeError {
    fn from(err: PathError) -> Self {
        Self::InvalidPath(err)
    }
}

/// Builds an encoded object.
#[derive(Clone, Debug, Default)]
pub struct Writer {
    buf: Vec<u8>,
}

impl Writer {
    /// Start an object with its two-byte header: kind, then format version.
    pub fn with_header(kind: u8) -> Self {
        Self {
            buf: vec![kind, FORMAT_VERSION],
        }
    }

    pub fn u8(&mut self, value: u8) -> &mut Self {
        self.buf.push(value);
        self
    }

    /// Unsigned LEB128: seven bits per byte, low bits first, high bit set on
    /// every byte but the last. Always written in the minimum number of bytes.
    pub fn varint(&mut self, mut value: u64) -> &mut Self {
        while value >= 0x80 {
            self.buf.push((value as u8 & 0x7f) | 0x80);
            value >>= 7;
        }
        self.buf.push(value as u8);
        self
    }

    /// A varint length followed by the bytes.
    pub fn bytes(&mut self, value: &[u8]) -> &mut Self {
        self.varint(value.len() as u64);
        self.buf.extend_from_slice(value);
        self
    }

    /// A string, as length-prefixed UTF-8.
    pub fn str(&mut self, value: &str) -> &mut Self {
        self.bytes(value.as_bytes())
    }

    /// A 32-byte ID, written raw with no length prefix.
    pub fn id(&mut self, value: &[u8; ID_LEN]) -> &mut Self {
        self.buf.extend_from_slice(value);
        self
    }

    /// A signed integer as 8 bytes, big-endian two's complement.
    pub fn i64(&mut self, value: i64) -> &mut Self {
        self.buf.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub fn finish(self) -> Vec<u8> {
        self.buf
    }
}

/// Reads an encoded object, enforcing canonical form.
#[derive(Clone, Debug)]
pub struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    /// Start reading an object, checking its header against `kind`.
    pub fn with_header(data: &'a [u8], kind: u8) -> Result<Self, DecodeError> {
        let mut reader = Self::new(data);
        let found_kind = reader.u8()?;
        if found_kind != kind {
            return Err(DecodeError::WrongKind {
                expected: kind,
                found: found_kind,
            });
        }
        let version = reader.u8()?;
        if version != FORMAT_VERSION {
            return Err(DecodeError::UnsupportedVersion { found: version });
        }
        Ok(reader)
    }

    /// Bytes not yet read.
    pub fn remaining(&self) -> usize {
        self.data.len()
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], DecodeError> {
        if len > self.data.len() {
            return Err(DecodeError::UnexpectedEof);
        }
        let (head, tail) = self.data.split_at(len);
        self.data = tail;
        Ok(head)
    }

    pub fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    /// Read a minimally encoded unsigned LEB128 varint.
    pub fn varint(&mut self) -> Result<u64, DecodeError> {
        let mut value = 0u64;
        for i in 0..10 {
            let byte = self.u8()?;
            // The tenth byte can only carry bit 63, so it must be 0 or 1.
            if i == 9 && byte > 1 {
                return Err(DecodeError::VarintOverflow);
            }
            value |= u64::from(byte & 0x7f) << (7 * i);
            if byte & 0x80 == 0 {
                // A final zero byte after a continuation is padding.
                if i > 0 && byte == 0 {
                    return Err(DecodeError::NonCanonicalVarint);
                }
                return Ok(value);
            }
        }
        Err(DecodeError::VarintOverflow)
    }

    /// A length-prefixed byte string. The length is checked against the bytes
    /// actually left, so a huge claimed length never allocates.
    pub fn bytes(&mut self) -> Result<&'a [u8], DecodeError> {
        let len = self.varint()?;
        let len = usize::try_from(len).map_err(|_| DecodeError::UnexpectedEof)?;
        self.take(len)
    }

    /// A length-prefixed UTF-8 string.
    pub fn str(&mut self) -> Result<&'a str, DecodeError> {
        std::str::from_utf8(self.bytes()?).map_err(|_| DecodeError::InvalidUtf8)
    }

    /// A raw 32-byte ID.
    pub fn id(&mut self) -> Result<[u8; ID_LEN], DecodeError> {
        let mut out = [0u8; ID_LEN];
        out.copy_from_slice(self.take(ID_LEN)?);
        Ok(out)
    }

    /// A signed integer written by [`Writer::i64`].
    pub fn i64(&mut self) -> Result<i64, DecodeError> {
        let mut out = [0u8; 8];
        out.copy_from_slice(self.take(8)?);
        Ok(i64::from_be_bytes(out))
    }

    /// Succeed only if every byte was consumed.
    pub fn finish(self) -> Result<(), DecodeError> {
        if self.data.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::TrailingBytes {
                extra: self.data.len(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded_varint(value: u64) -> Vec<u8> {
        let mut w = Writer::default();
        w.varint(value);
        w.finish()
    }

    #[test]
    fn varint_known_encodings() {
        assert_eq!(encoded_varint(0), [0x00]);
        assert_eq!(encoded_varint(1), [0x01]);
        assert_eq!(encoded_varint(127), [0x7f]);
        assert_eq!(encoded_varint(128), [0x80, 0x01]);
        assert_eq!(encoded_varint(300), [0xac, 0x02]);
        assert_eq!(encoded_varint(16_383), [0xff, 0x7f]);
        assert_eq!(encoded_varint(16_384), [0x80, 0x80, 0x01]);
        assert_eq!(
            encoded_varint(u64::MAX),
            [0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]
        );
    }

    #[test]
    fn varint_round_trips_edge_values() {
        for value in [
            0,
            1,
            127,
            128,
            255,
            256,
            16_383,
            16_384,
            u64::from(u32::MAX),
            u64::from(u32::MAX) + 1,
            1 << 62,
            1 << 63,
            u64::MAX - 1,
            u64::MAX,
        ] {
            let bytes = encoded_varint(value);
            let mut reader = Reader::new(&bytes);
            assert_eq!(reader.varint(), Ok(value), "value {value}");
            assert_eq!(reader.finish(), Ok(()));
        }
    }

    #[test]
    fn varint_rejects_padding() {
        for bytes in [
            &[0x80, 0x00][..],
            &[0x81, 0x00],
            &[0xff, 0x80, 0x00],
            &[0x80, 0x80, 0x80, 0x00],
        ] {
            assert_eq!(
                Reader::new(bytes).varint(),
                Err(DecodeError::NonCanonicalVarint),
                "{bytes:02x?}"
            );
        }
    }

    #[test]
    fn varint_rejects_overflow() {
        // Tenth byte carries more than bit 63.
        let mut too_big = vec![0xff; 9];
        too_big.push(0x02);
        assert_eq!(
            Reader::new(&too_big).varint(),
            Err(DecodeError::VarintOverflow)
        );
        // Continuation bit still set on the tenth byte.
        let mut runs_on = vec![0xff; 9];
        runs_on.push(0x81);
        assert_eq!(
            Reader::new(&runs_on).varint(),
            Err(DecodeError::VarintOverflow)
        );
    }

    #[test]
    fn varint_rejects_truncation() {
        assert_eq!(Reader::new(&[]).varint(), Err(DecodeError::UnexpectedEof));
        assert_eq!(
            Reader::new(&[0x80]).varint(),
            Err(DecodeError::UnexpectedEof)
        );
    }

    #[test]
    fn strings_and_bytes_round_trip() {
        let mut w = Writer::default();
        w.str("héllo").bytes(&[0, 1, 2]).str("");
        let bytes = w.finish();
        let mut r = Reader::new(&bytes);
        assert_eq!(r.str(), Ok("héllo"));
        assert_eq!(r.bytes(), Ok(&[0u8, 1, 2][..]));
        assert_eq!(r.str(), Ok(""));
        assert_eq!(r.finish(), Ok(()));
    }

    #[test]
    fn huge_claimed_length_is_an_error_not_an_allocation() {
        let mut w = Writer::default();
        w.varint(u64::MAX);
        let bytes = w.finish();
        assert_eq!(Reader::new(&bytes).bytes(), Err(DecodeError::UnexpectedEof));
        let mut w = Writer::default();
        w.varint(1 << 40).u8(7);
        let bytes = w.finish();
        assert_eq!(Reader::new(&bytes).bytes(), Err(DecodeError::UnexpectedEof));
    }

    #[test]
    fn invalid_utf8_is_rejected() {
        let mut w = Writer::default();
        w.bytes(&[0xff, 0xfe]);
        let bytes = w.finish();
        assert_eq!(Reader::new(&bytes).str(), Err(DecodeError::InvalidUtf8));
    }

    #[test]
    fn ids_and_i64_round_trip() {
        let id = [0x5a; ID_LEN];
        let mut w = Writer::default();
        w.id(&id).i64(-2).i64(i64::MIN).i64(i64::MAX);
        let bytes = w.finish();
        assert_eq!(bytes.len(), ID_LEN + 24);
        let mut r = Reader::new(&bytes);
        assert_eq!(r.id(), Ok(id));
        assert_eq!(r.i64(), Ok(-2));
        assert_eq!(r.i64(), Ok(i64::MIN));
        assert_eq!(r.i64(), Ok(i64::MAX));
        assert_eq!(r.finish(), Ok(()));
        assert_eq!(
            Reader::new(&bytes[..ID_LEN - 1]).id(),
            Err(DecodeError::UnexpectedEof)
        );
    }

    #[test]
    fn i64_is_big_endian_twos_complement() {
        let mut w = Writer::default();
        w.i64(1).i64(-1);
        assert_eq!(
            w.finish(),
            [
                0, 0, 0, 0, 0, 0, 0, 1, 255, 255, 255, 255, 255, 255, 255, 255
            ]
        );
    }

    #[test]
    fn header_is_checked() {
        let mut w = Writer::with_header(KIND_TREE);
        w.u8(9);
        let bytes = w.finish();
        assert_eq!(bytes[..2], [KIND_TREE, FORMAT_VERSION]);

        let mut r = Reader::with_header(&bytes, KIND_TREE).unwrap();
        assert_eq!(r.u8(), Ok(9));

        assert_eq!(
            Reader::with_header(&bytes, KIND_CHANGESET).unwrap_err(),
            DecodeError::WrongKind {
                expected: KIND_CHANGESET,
                found: KIND_TREE
            }
        );
        assert_eq!(
            Reader::with_header(&[KIND_TREE, 2], KIND_TREE).unwrap_err(),
            DecodeError::UnsupportedVersion { found: 2 }
        );
        assert_eq!(
            Reader::with_header(&[KIND_TREE], KIND_TREE).unwrap_err(),
            DecodeError::UnexpectedEof
        );
    }

    #[test]
    fn finish_reports_trailing_bytes() {
        let mut r = Reader::new(&[1, 2, 3]);
        r.u8().unwrap();
        assert_eq!(r.remaining(), 2);
        assert_eq!(r.finish(), Err(DecodeError::TrailingBytes { extra: 2 }));
    }
}
