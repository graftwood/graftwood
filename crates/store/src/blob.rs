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
/// A stored blob, as listed for garbage collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlobEntry {
    pub id: BlobId,
    /// When it was last stored, in Unix seconds. Storing a blob that exists
    /// renews this, so a blob someone is about to use is never old.
    pub stored_at: u64,
    /// Bytes of the stored frame.
    pub size: u64,
}

pub trait BlobStore: Send + Sync {
    /// Store `frame` under `id`. The caller guarantees the frame opens to the
    /// blob `id`. Use [`put_frame_verified`](Self::put_frame_verified) when
    /// that has not been checked. Storing an ID that exists is a no-op.
    fn put_frame(&self, repo: &RepoId, id: &BlobId, frame: &[u8]) -> Result<(), StoreError>;

    /// The stored frame, or `None` if the blob is not present.
    fn get_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, StoreError>;

    fn contains(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError>;

    /// Store many frames, each of which the caller guarantees opens to the blob
    /// it is listed with, and make them all durable before returning. Backends
    /// that pay a fixed price to make writes durable should share it across the
    /// batch; the default stores them one at a time.
    fn put_frames(&self, repo: &RepoId, frames: &[(BlobId, Vec<u8>)]) -> Result<(), StoreError> {
        for (id, frame) in frames {
            self.put_frame(repo, id, frame)?;
        }
        Ok(())
    }

    /// Frame and store a blob, returning its ID. A blob that is already
    /// stored is renewed (see [`touch`](Self::touch)), not written again.
    fn put(&self, repo: &RepoId, blob: &Blob) -> Result<BlobId, StoreError> {
        let id = blob.id();
        if self.contains(repo, &id)? {
            self.touch(repo, &id)?;
        } else {
            let framed = frame::encode(blob.content())
                .map_err(|err| StoreError::Integrity(IntegrityError::Frame(err)))?;
            self.put_frame(repo, &id, &framed)?;
        }
        Ok(id)
    }

    /// Whether this backend can list and delete blobs, which garbage
    /// collection of blobs needs.
    fn can_sweep(&self) -> bool {
        false
    }

    /// Renew a stored blob's time, so it is not swept as old.
    fn touch(&self, repo: &RepoId, id: &BlobId) -> Result<(), StoreError> {
        let _ = (repo, id);
        Ok(())
    }

    /// Up to `limit` blobs with IDs after `after`, in ID order.
    fn list_blobs(
        &self,
        repo: &RepoId,
        after: Option<&BlobId>,
        limit: usize,
    ) -> Result<Vec<BlobEntry>, StoreError> {
        let _ = (repo, after, limit);
        Err(StoreError::backend_msg(
            "this blob store cannot list its blobs",
        ))
    }

    /// Remove a blob. `false` if it was not there.
    fn delete_blob(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError> {
        let _ = (repo, id);
        Err(StoreError::backend_msg(
            "this blob store cannot delete blobs",
        ))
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
