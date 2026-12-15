//! Integrity checks: confirm fetched bytes are the object they claim to be.
//!
//! Everything in graftwood is content-addressed, so any tier (cache, daemon,
//! server, storage) can hand back wrong bytes through corruption or a bug, and
//! the receiver can always tell by re-hashing. These helpers do that check and
//! decode in one step, so unverified data never turns into a typed object.
//!
//! IDs are public hashes of public content, not secrets, so ordinary equality
//! is fine here.

use std::error::Error;
use std::fmt;

use crate::blob::{Blob, BlobTooLarge, check_size};
use crate::changeset::Changeset;
use crate::encoding::DecodeError;
use crate::frame::{self, FrameError};
use crate::id::{BlobId, ChangesetId, ID_LEN, TreeId};
use crate::tree::Tree;

/// Which kind of object a check was about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObjectKind {
    Blob,
    Tree,
    Changeset,
}

impl fmt::Display for ObjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Blob => "blob",
            Self::Tree => "tree",
            Self::Changeset => "changeset",
        })
    }
}

/// Why fetched bytes were not accepted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntegrityError {
    /// The bytes hash to a different ID than expected.
    Mismatch {
        kind: ObjectKind,
        expected: [u8; ID_LEN],
        actual: [u8; ID_LEN],
    },
    /// The content is over the blob size limit.
    TooLarge(BlobTooLarge),
    /// The storage frame could not be opened.
    Frame(FrameError),
    /// The bytes matched their ID but are not a valid encoded object.
    Decode(DecodeError),
}

fn hex(bytes: &[u8; ID_LEN]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl fmt::Display for IntegrityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mismatch {
                kind,
                expected,
                actual,
            } => write!(
                f,
                "{kind} hashes to {}, expected {}",
                hex(actual),
                hex(expected)
            ),
            Self::TooLarge(err) => write!(f, "{err}"),
            Self::Frame(err) => write!(f, "bad storage frame: {err}"),
            Self::Decode(err) => write!(f, "invalid object: {err}"),
        }
    }
}

impl Error for IntegrityError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::TooLarge(err) => Some(err),
            Self::Frame(err) => Some(err),
            Self::Decode(err) => Some(err),
            Self::Mismatch { .. } => None,
        }
    }
}

impl From<FrameError> for IntegrityError {
    fn from(err: FrameError) -> Self {
        Self::Frame(err)
    }
}

impl From<DecodeError> for IntegrityError {
    fn from(err: DecodeError) -> Self {
        Self::Decode(err)
    }
}

/// Check that `content` is the blob `expected`.
pub fn verify_blob(expected: &BlobId, content: &[u8]) -> Result<(), IntegrityError> {
    check_size(content.len() as u64).map_err(IntegrityError::TooLarge)?;
    let actual = BlobId::of(content);
    if actual == *expected {
        Ok(())
    } else {
        Err(IntegrityError::Mismatch {
            kind: ObjectKind::Blob,
            expected: *expected.as_bytes(),
            actual: *actual.as_bytes(),
        })
    }
}

/// Open a storage frame and return the blob, but only if it is `expected`.
pub fn open_blob_frame(expected: &BlobId, frame: &[u8]) -> Result<Blob, IntegrityError> {
    let content = frame::decode(frame)?;
    verify_blob(expected, &content)?;
    Blob::new(content).map_err(IntegrityError::TooLarge)
}

/// Check that `encoded` is the tree `expected`, then decode it.
pub fn verify_tree(expected: &TreeId, encoded: &[u8]) -> Result<Tree, IntegrityError> {
    let actual = TreeId::of_encoded(encoded);
    if actual != *expected {
        return Err(IntegrityError::Mismatch {
            kind: ObjectKind::Tree,
            expected: *expected.as_bytes(),
            actual: *actual.as_bytes(),
        });
    }
    Ok(Tree::decode(encoded)?)
}

/// Check that `encoded` is the changeset `expected`, then decode it.
pub fn verify_changeset(
    expected: &ChangesetId,
    encoded: &[u8],
) -> Result<Changeset, IntegrityError> {
    let actual = ChangesetId::of_encoded(encoded);
    if actual != *expected {
        return Err(IntegrityError::Mismatch {
            kind: ObjectKind::Changeset,
            expected: *expected.as_bytes(),
            actual: *actual.as_bytes(),
        });
    }
    Ok(Changeset::decode(encoded)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changeset::Change;
    use crate::path::{Name, RepoPath};
    use crate::tree::{FileMode, TreeEntry};

    fn sample_tree() -> Tree {
        Tree::from_iter([(
            Name::new("f").unwrap(),
            TreeEntry::File {
                blob: BlobId::of(b"content"),
                mode: FileMode::Regular,
            },
        )])
    }

    fn sample_changeset() -> Changeset {
        Changeset::new(
            vec![],
            vec![Change::Delete {
                path: RepoPath::new("gone").unwrap(),
            }],
            "me".into(),
            "msg".into(),
            1,
        )
        .unwrap()
    }

    #[test]
    fn good_blob_passes() {
        let content = b"hello world";
        assert_eq!(verify_blob(&BlobId::of(content), content), Ok(()));
        assert_eq!(verify_blob(&BlobId::of(b""), b""), Ok(()));
    }

    #[test]
    fn any_single_byte_change_is_caught() {
        let content = b"integrity matters".to_vec();
        let id = BlobId::of(&content);
        for i in 0..content.len() {
            let mut bad = content.clone();
            bad[i] ^= 1;
            assert!(
                matches!(
                    verify_blob(&id, &bad),
                    Err(IntegrityError::Mismatch {
                        kind: ObjectKind::Blob,
                        ..
                    })
                ),
                "flip at {i} went unnoticed"
            );
        }
        // Truncation and extension too.
        assert!(verify_blob(&id, &content[..content.len() - 1]).is_err());
        assert!(verify_blob(&id, &[&content[..], b"!"].concat()).is_err());
    }

    #[test]
    fn mismatch_reports_both_ids() {
        let expected = BlobId::of(b"a");
        let err = verify_blob(&expected, b"b").unwrap_err();
        assert_eq!(
            err,
            IntegrityError::Mismatch {
                kind: ObjectKind::Blob,
                expected: *expected.as_bytes(),
                actual: *BlobId::of(b"b").as_bytes(),
            }
        );
        let text = err.to_string();
        assert!(text.contains(&BlobId::of(b"a").to_hex()), "{text}");
        assert!(text.contains(&BlobId::of(b"b").to_hex()), "{text}");
    }

    #[test]
    fn frames_open_only_for_the_right_blob() {
        let content = b"the same sentence, repeated. ".repeat(200);
        let id = BlobId::of(&content);
        let framed = frame::encode(&content).unwrap();

        let blob = open_blob_frame(&id, &framed).unwrap();
        assert_eq!(blob.content(), content);
        assert_eq!(blob.id(), id);

        assert!(matches!(
            open_blob_frame(&BlobId::of(b"other"), &framed),
            Err(IntegrityError::Mismatch { .. })
        ));
        assert!(matches!(
            open_blob_frame(&id, &[]),
            Err(IntegrityError::Frame(FrameError::Empty))
        ));
    }

    #[test]
    fn raw_frames_are_verified_too() {
        let id = BlobId::of(b"tiny");
        let framed = frame::encode(b"tiny").unwrap();
        assert!(open_blob_frame(&id, &framed).is_ok());
        let mut tampered = framed.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(matches!(
            open_blob_frame(&id, &tampered),
            Err(IntegrityError::Mismatch { .. })
        ));
    }

    #[test]
    fn corrupted_frames_never_yield_a_blob() {
        let content = b"compressible compressible compressible ".repeat(100);
        let id = BlobId::of(&content);
        let framed = frame::encode(&content).unwrap();
        for i in 1..framed.len() {
            let mut bad = framed.clone();
            bad[i] ^= 0x55;
            assert!(open_blob_frame(&id, &bad).is_err(), "flip at {i}");
        }
    }

    #[test]
    fn trees_verify_and_decode() {
        let tree = sample_tree();
        let encoded = tree.encode();
        assert_eq!(verify_tree(&tree.id(), &encoded), Ok(tree));
    }

    #[test]
    fn tampered_trees_are_rejected() {
        let tree = sample_tree();
        let id = tree.id();
        let mut encoded = tree.encode();
        let last = encoded.len() - 1;
        encoded[last] ^= 1;
        assert!(matches!(
            verify_tree(&id, &encoded),
            Err(IntegrityError::Mismatch {
                kind: ObjectKind::Tree,
                ..
            })
        ));
    }

    #[test]
    fn matching_hash_of_garbage_is_a_decode_error() {
        let garbage = b"not a tree at all";
        let id = TreeId::of_encoded(garbage);
        assert!(matches!(
            verify_tree(&id, garbage),
            Err(IntegrityError::Decode(_))
        ));
        let id = ChangesetId::of_encoded(garbage);
        assert!(matches!(
            verify_changeset(&id, garbage),
            Err(IntegrityError::Decode(_))
        ));
    }

    #[test]
    fn changesets_verify_and_decode() {
        let cs = sample_changeset();
        let encoded = cs.encode();
        assert_eq!(verify_changeset(&cs.id(), &encoded), Ok(cs.clone()));

        let mut bad = encoded.clone();
        bad[3] ^= 1;
        assert!(matches!(
            verify_changeset(&cs.id(), &bad),
            Err(IntegrityError::Mismatch {
                kind: ObjectKind::Changeset,
                ..
            })
        ));
    }

    #[test]
    fn an_id_of_one_kind_never_verifies_another() {
        // The same bytes under a different kind's ID must not verify, which is
        // what domain separation is for.
        let tree = sample_tree();
        let encoded = tree.encode();
        let as_blob_id = TreeId::from_bytes(*BlobId::of(&encoded).as_bytes());
        assert!(matches!(
            verify_tree(&as_blob_id, &encoded),
            Err(IntegrityError::Mismatch { .. })
        ));
        let as_changeset_id = TreeId::from_bytes(*ChangesetId::of_encoded(&encoded).as_bytes());
        assert!(verify_tree(&as_changeset_id, &encoded).is_err());
    }
}
