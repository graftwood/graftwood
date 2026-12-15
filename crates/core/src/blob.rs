//! Blobs: file content as opaque bytes, with a size limit (ADR 0010).
//!
//! The data model makes no distinction between text and binary files. A blob
//! is exactly the bytes given: no newline conversion, no encoding checks and no
//! content sniffing, so any file round-trips unchanged. Anything that wants to
//! treat text specially (diffs, merges) must decide that itself from the bytes.
//!
//! Blobs are held whole in memory and are not chunked in format version 1, so
//! each one is limited to [`MAX_BLOB_SIZE`] bytes.

use std::error::Error;
use std::fmt;

use crate::id::BlobId;

/// Largest blob the format accepts: 256 MiB. A deployment may set a lower
/// limit, but never a higher one.
pub const MAX_BLOB_SIZE: u64 = 256 * 1024 * 1024;

/// A blob was over [`MAX_BLOB_SIZE`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlobTooLarge {
    pub len: u64,
    pub max: u64,
}

impl fmt::Display for BlobTooLarge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "blob is {} bytes, the limit is {}", self.len, self.max)
    }
}

impl Error for BlobTooLarge {}

/// Check a length against [`MAX_BLOB_SIZE`] before reading or allocating.
pub fn check_size(len: u64) -> Result<(), BlobTooLarge> {
    if len > MAX_BLOB_SIZE {
        Err(BlobTooLarge {
            len,
            max: MAX_BLOB_SIZE,
        })
    } else {
        Ok(())
    }
}

/// File content that is within the size limit.
#[derive(Clone, PartialEq, Eq)]
pub struct Blob {
    content: Vec<u8>,
}

impl Blob {
    pub fn new(content: Vec<u8>) -> Result<Self, BlobTooLarge> {
        check_size(content.len() as u64)?;
        Ok(Self { content })
    }

    pub fn content(&self) -> &[u8] {
        &self.content
    }

    pub fn into_content(self) -> Vec<u8> {
        self.content
    }

    pub fn len(&self) -> usize {
        self.content.len()
    }

    pub fn is_empty(&self) -> bool {
        self.content.is_empty()
    }

    pub fn id(&self) -> BlobId {
        BlobId::of(&self.content)
    }
}

impl fmt::Debug for Blob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Blob({} bytes)", self.content.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_limit_boundary() {
        assert_eq!(MAX_BLOB_SIZE, 268_435_456);
        assert_eq!(check_size(0), Ok(()));
        assert_eq!(check_size(MAX_BLOB_SIZE), Ok(()));
        assert_eq!(
            check_size(MAX_BLOB_SIZE + 1),
            Err(BlobTooLarge {
                len: MAX_BLOB_SIZE + 1,
                max: MAX_BLOB_SIZE
            })
        );
        assert!(check_size(u64::MAX).is_err());
    }

    #[test]
    fn empty_blob_is_allowed() {
        let blob = Blob::new(Vec::new()).unwrap();
        assert!(blob.is_empty());
        assert_eq!(blob.id(), BlobId::of(b""));
    }

    #[test]
    fn content_is_kept_byte_for_byte() {
        let all_bytes: Vec<u8> = (0..=255).collect();
        let tricky: [&[u8]; 5] = [
            &all_bytes,
            b"line one\r\nline two\r\n",
            b"line one\nline two\n",
            b"nul\0in\0the\0middle",
            &[0xff, 0xfe, 0xfd, 0x80],
        ];
        for content in tricky {
            let blob = Blob::new(content.to_vec()).unwrap();
            assert_eq!(blob.content(), content);
            assert_eq!(blob.len(), content.len());
            assert_eq!(blob.id(), BlobId::of(content));
            assert_eq!(blob.into_content(), content);
        }
    }

    #[test]
    fn line_endings_change_the_id() {
        assert_ne!(BlobId::of(b"a\r\nb"), BlobId::of(b"a\nb"));
    }

    #[test]
    fn debug_does_not_dump_content() {
        let blob = Blob::new(b"secret".to_vec()).unwrap();
        assert_eq!(format!("{blob:?}"), "Blob(6 bytes)");
    }
}
