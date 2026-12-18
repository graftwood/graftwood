//! The blob upload API (task 3.1).
//!
//! File content reaches the server before the changeset that refers to it:
//! the client uploads each blob, then creates the changeset naming the blobs.
//! Uploads are content-addressed and idempotent, so a retried upload is
//! harmless, and every byte is checked against its ID on the way in.

use std::collections::HashSet;

use graftwood_core::blob::BlobTooLarge;
use graftwood_core::integrity::open_blob_frame;
use graftwood_core::{Blob, BlobId, RepoId};
use graftwood_store::{BlobStore, MetaStore};

use crate::{Server, ServerError};

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    fn check_blob_size(&self, len: u64) -> Result<(), ServerError> {
        let max = self.limits().max_blob_bytes;
        if len > max {
            return Err(ServerError::BlobTooLarge(BlobTooLarge { len, max }));
        }
        Ok(())
    }

    /// Store file content and return its ID. Uploading the same content again
    /// is a no-op that returns the same ID.
    pub fn upload_blob(&self, repo: &RepoId, content: Vec<u8>) -> Result<BlobId, ServerError> {
        self.check_blob_size(content.len() as u64)?;
        let blob = Blob::new(content).map_err(ServerError::BlobTooLarge)?;
        Ok(self.blobs().put(repo, &blob)?)
    }

    /// Store file content the client says has ID `expected`, after checking
    /// that it does. Nothing is stored if it does not.
    pub fn upload_blob_as(
        &self,
        repo: &RepoId,
        expected: &BlobId,
        content: Vec<u8>,
    ) -> Result<BlobId, ServerError> {
        self.check_blob_size(content.len() as u64)?;
        let actual = BlobId::of(&content);
        if actual != *expected {
            return Err(ServerError::IdMismatch {
                expected: *expected,
                actual,
            });
        }
        self.upload_blob(repo, content)
    }

    /// Store a blob that arrives already framed for storage (as another tier
    /// holds it), after opening the frame and checking it is exactly the blob
    /// `id`. Nothing is stored if the check fails.
    pub fn upload_blob_frame(
        &self,
        repo: &RepoId,
        id: &BlobId,
        frame: &[u8],
    ) -> Result<(), ServerError> {
        let blob = open_blob_frame(id, frame).map_err(ServerError::BadFrame)?;
        self.check_blob_size(blob.len() as u64)?;
        Ok(self.blobs().put_frame(repo, id, frame)?)
    }

    /// Store many blobs that arrive already framed, each checked exactly as
    /// for [`upload_blob_frame`](Self::upload_blob_frame), and make them all
    /// durable together, so the cost of syncing is shared. Every frame is
    /// checked before any is written: one bad one stores nothing.
    pub fn upload_blob_frames(
        &self,
        repo: &RepoId,
        blobs: &[(BlobId, Vec<u8>)],
    ) -> Result<(), ServerError> {
        let limits = self.limits();
        if blobs.len() > limits.max_upload_batch_blobs {
            return Err(ServerError::TooMany {
                what: "blobs",
                limit: limits.max_upload_batch_blobs,
                got: blobs.len(),
            });
        }
        let bytes: usize = blobs.iter().map(|(_, frame)| frame.len()).sum();
        if bytes > limits.max_upload_batch_bytes {
            return Err(ServerError::TooLong {
                what: "an upload batch",
                limit: limits.max_upload_batch_bytes,
                got: bytes,
            });
        }
        for (id, frame) in blobs {
            let blob = open_blob_frame(id, frame).map_err(ServerError::BadFrame)?;
            self.check_blob_size(blob.len() as u64)?;
        }
        Ok(self.blobs().put_frames(repo, blobs)?)
    }

    pub fn has_blob(&self, repo: &RepoId, id: &BlobId) -> Result<bool, ServerError> {
        Ok(self.blobs().contains(repo, id)?)
    }

    /// Which of `ids` the server does not have, each once, in the order first
    /// seen. A client calls this before committing so it uploads only what is
    /// missing.
    pub fn missing_blobs(&self, repo: &RepoId, ids: &[BlobId]) -> Result<Vec<BlobId>, ServerError> {
        let limit = self.limits().max_ids_per_query;
        if ids.len() > limit {
            return Err(ServerError::TooMany {
                what: "blob IDs",
                limit,
                got: ids.len(),
            });
        }
        let mut seen = HashSet::new();
        let mut missing = Vec::new();
        for id in ids {
            if seen.insert(*id) && !self.blobs().contains(repo, id)? {
                missing.push(*id);
            }
        }
        Ok(missing)
    }
}

#[cfg(test)]
mod tests {
    use graftwood_core::frame;
    use graftwood_store::{FsBlobStore, SqliteStore};

    use super::*;
    use crate::Limits;

    fn repo() -> RepoId {
        RepoId::new("uploads").unwrap()
    }

    #[test]
    fn upload_returns_the_content_id_and_is_idempotent() {
        let server = Server::in_memory();
        let id = server.upload_blob(&repo(), b"hello".to_vec()).unwrap();
        assert_eq!(id, BlobId::of(b"hello"));
        assert_eq!(server.upload_blob(&repo(), b"hello".to_vec()).unwrap(), id);
        assert!(server.has_blob(&repo(), &id).unwrap());
        let stored = server.blobs().get(&repo(), &id).unwrap().unwrap();
        assert_eq!(stored.content(), b"hello");
    }

    #[test]
    fn empty_and_binary_content_are_fine() {
        let server = Server::in_memory();
        let all: Vec<u8> = (0..=255).collect();
        for content in [Vec::new(), all, b"crlf\r\n".to_vec()] {
            let id = server.upload_blob(&repo(), content.clone()).unwrap();
            assert_eq!(
                server.blobs().get(&repo(), &id).unwrap().unwrap().content(),
                content
            );
        }
    }

    #[test]
    fn a_claimed_id_must_match_the_content() {
        let server = Server::in_memory();
        let right = BlobId::of(b"payload");
        assert_eq!(
            server
                .upload_blob_as(&repo(), &right, b"payload".to_vec())
                .unwrap(),
            right
        );

        let wrong = BlobId::of(b"something else");
        let err = server
            .upload_blob_as(&repo(), &wrong, b"payload".to_vec())
            .unwrap_err();
        assert!(
            matches!(err, ServerError::IdMismatch { expected, actual }
                if expected == wrong && actual == right),
            "{err}"
        );
        assert!(!server.has_blob(&repo(), &wrong).unwrap());
    }

    #[test]
    fn oversized_blobs_are_refused_before_anything_is_stored() {
        let server = Server::in_memory().with_limits(Limits {
            max_blob_bytes: 10,
            ..Limits::default()
        });
        assert!(server.upload_blob(&repo(), vec![0; 10]).is_ok());
        let err = server.upload_blob(&repo(), vec![0; 11]).unwrap_err();
        assert!(matches!(err, ServerError::BlobTooLarge(_)), "{err}");
        assert!(!server.has_blob(&repo(), &BlobId::of(&[0; 11])).unwrap());

        let claimed = BlobId::of(&[1; 11]);
        assert!(matches!(
            server.upload_blob_as(&repo(), &claimed, vec![1; 11]),
            Err(ServerError::BlobTooLarge(_))
        ));
    }

    #[test]
    fn limits_cannot_exceed_the_format_maximum() {
        let server = Server::in_memory().with_limits(Limits {
            max_blob_bytes: u64::MAX,
            ..Limits::default()
        });
        assert_eq!(
            server.limits().max_blob_bytes,
            graftwood_core::MAX_BLOB_SIZE
        );
    }

    #[test]
    fn frames_are_verified_before_they_are_stored() {
        let server = Server::in_memory();
        let content = b"already framed. ".repeat(100);
        let id = BlobId::of(&content);
        let framed = frame::encode(&content).unwrap();
        server.upload_blob_frame(&repo(), &id, &framed).unwrap();
        assert_eq!(
            server.blobs().get(&repo(), &id).unwrap().unwrap().content(),
            content
        );

        // A valid frame for different content.
        let other = BlobId::of(b"not this");
        let err = server
            .upload_blob_frame(&repo(), &other, &framed)
            .unwrap_err();
        assert!(matches!(err, ServerError::BadFrame(_)), "{err}");
        assert!(!server.has_blob(&repo(), &other).unwrap());

        // Garbage.
        for junk in [&[][..], &[7, 7, 7]] {
            let id = BlobId::of(junk);
            assert!(server.upload_blob_frame(&repo(), &id, junk).is_err());
            assert!(!server.has_blob(&repo(), &id).unwrap());
        }
    }

    fn batch(texts: &[&str]) -> Vec<(BlobId, Vec<u8>)> {
        texts
            .iter()
            .map(|t| {
                (
                    BlobId::of(t.as_bytes()),
                    frame::encode(t.as_bytes()).unwrap(),
                )
            })
            .collect()
    }

    #[test]
    fn a_batch_stores_every_blob_and_repeating_it_is_harmless() {
        let server = Server::in_memory();
        let blobs = batch(&["one", "two", "three"]);
        server.upload_blob_frames(&repo(), &blobs).unwrap();
        server.upload_blob_frames(&repo(), &blobs).unwrap();
        server.upload_blob_frames(&repo(), &[]).unwrap();
        for (id, _) in &blobs {
            assert!(server.has_blob(&repo(), id).unwrap());
        }
    }

    #[test]
    fn one_bad_frame_in_a_batch_stores_nothing() {
        let server = Server::in_memory();
        let mut blobs = batch(&["fine", "also fine"]);
        // A valid frame, for other content than the ID says.
        blobs.push((BlobId::of(b"claimed"), frame::encode(b"actual").unwrap()));
        let err = server.upload_blob_frames(&repo(), &blobs).unwrap_err();
        assert!(matches!(err, ServerError::BadFrame(_)), "{err}");
        for (id, _) in &blobs {
            assert!(!server.has_blob(&repo(), id).unwrap(), "nothing was stored");
        }
    }

    #[test]
    fn a_batch_is_bounded_in_count_and_in_bytes() {
        let server = Server::in_memory().with_limits(crate::Limits {
            max_upload_batch_blobs: 3,
            max_upload_batch_bytes: 200,
            ..crate::Limits::default()
        });
        let too_many = batch(&["a", "b", "c", "d"]);
        assert!(matches!(
            server.upload_blob_frames(&repo(), &too_many).unwrap_err(),
            ServerError::TooMany { .. }
        ));
        // Bytes that do not compress, so the frame is bigger than the cap.
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let noise: Vec<u8> = (0..600)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect();
        let framed = frame::encode(&noise).unwrap();
        assert!(framed.len() > 200);
        let too_big = vec![(BlobId::of(&noise), framed)];
        assert!(matches!(
            server.upload_blob_frames(&repo(), &too_big).unwrap_err(),
            ServerError::TooLong { .. }
        ));
        assert!(
            server
                .upload_blob_frames(&repo(), &batch(&["a", "b", "c"]))
                .is_ok()
        );
    }

    #[test]
    fn missing_blobs_reports_each_absent_id_once() {
        let server = Server::in_memory();
        let have = server.upload_blob(&repo(), b"have".to_vec()).unwrap();
        let (gone_a, gone_b) = (BlobId::of(b"gone a"), BlobId::of(b"gone b"));

        let missing = server
            .missing_blobs(&repo(), &[gone_b, have, gone_a, gone_b, have])
            .unwrap();
        assert_eq!(missing, [gone_b, gone_a]);
        assert!(server.missing_blobs(&repo(), &[]).unwrap().is_empty());
        assert!(server.missing_blobs(&repo(), &[have]).unwrap().is_empty());

        // Uploading what was missing empties the answer.
        server.upload_blob(&repo(), b"gone a".to_vec()).unwrap();
        assert_eq!(
            server.missing_blobs(&repo(), &[gone_a, gone_b]).unwrap(),
            [gone_b]
        );
    }

    #[test]
    fn a_query_over_the_limit_is_refused() {
        let server = Server::in_memory().with_limits(Limits {
            max_ids_per_query: 3,
            ..Limits::default()
        });
        let ids: Vec<BlobId> = (0..4u8).map(|i| BlobId::of(&[i])).collect();
        assert!(server.missing_blobs(&repo(), &ids[..3]).is_ok());
        assert!(matches!(
            server.missing_blobs(&repo(), &ids),
            Err(ServerError::TooMany {
                limit: 3,
                got: 4,
                ..
            })
        ));
    }

    #[test]
    fn repositories_do_not_share_blobs() {
        let server = Server::in_memory();
        let id = server.upload_blob(&repo(), b"mine".to_vec()).unwrap();
        let other = RepoId::new("other").unwrap();
        assert_eq!(server.missing_blobs(&other, &[id]).unwrap(), [id]);
    }

    #[test]
    fn works_with_durable_stores() {
        let dir = tempfile::tempdir().unwrap();
        let blobs = FsBlobStore::open(dir.path().join("blobs")).unwrap();
        let meta = SqliteStore::open(dir.path().join("meta.db")).unwrap();
        let server = Server::new(blobs, meta);
        let id = server.upload_blob(&repo(), b"durable".to_vec()).unwrap();
        assert!(server.has_blob(&repo(), &id).unwrap());
    }
}
