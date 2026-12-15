//! Blob storage: file content, addressed by ID, framed for storage.

use graftwood_core::frame;
use graftwood_core::integrity::{IntegrityError, open_blob_frame};
use graftwood_core::{Blob, BlobId, RepoId};

use crate::error::StoreError;

/// Stores blobs as storage frames (see `graftwood_core::frame`), keyed by
/// repository and blob ID. Implementations store and return the frame bytes.
/// Callers normally use the provided [`put`](Self::put) and
/// [`get`](Self::get), which frame and verify for them.
///
/// Writes are idempotent: a blob's ID is the hash of its content, so storing
/// the same ID twice stores the same thing.
pub trait BlobStore: Send + Sync {
    /// Store `frame` under `id`. The caller guarantees the frame opens to the
    /// blob `id`. Use [`put_frame_verified`](Self::put_frame_verified) when
    /// that has not been checked. Storing an ID that exists is a no-op.
    fn put_frame(&self, repo: &RepoId, id: &BlobId, frame: &[u8]) -> Result<(), StoreError>;

    /// The stored frame, or `None` if the blob is not present.
    fn get_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, StoreError>;

    fn contains(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError>;

    /// Frame and store a blob, returning its ID.
    fn put(&self, repo: &RepoId, blob: &Blob) -> Result<BlobId, StoreError> {
        let id = blob.id();
        if !self.contains(repo, &id)? {
            let framed = frame::encode(blob.content())
                .map_err(|err| StoreError::Integrity(IntegrityError::Frame(err)))?;
            self.put_frame(repo, &id, &framed)?;
        }
        Ok(id)
    }

    /// Store a frame received from elsewhere, after checking that it opens to
    /// exactly the blob `id`. Nothing is stored if the check fails.
    fn put_frame_verified(
        &self,
        repo: &RepoId,
        id: &BlobId,
        frame: &[u8],
    ) -> Result<(), StoreError> {
        open_blob_frame(id, frame)?;
        self.put_frame(repo, id, frame)
    }

    /// Fetch a blob, opening its frame and verifying it against `id`, so
    /// corrupted storage is reported instead of returned.
    fn get(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Blob>, StoreError> {
        match self.get_frame(repo, id)? {
            Some(framed) => Ok(Some(open_blob_frame(id, &framed)?)),
            None => Ok(None),
        }
    }
}
