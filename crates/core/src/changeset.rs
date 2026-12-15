//! Changesets: the unit of work.
//!
//! A changeset is a write-ahead-log entry. Unlike a git commit it does not
//! point at a tree. It records the files changed relative to its first parent,
//! plus content-addressed pointers to the new blobs. Everything else (trees,
//! blame, history) is derived from the chain of changesets.
//!
//! A [`Changeset`] can only be built through [`Changeset::new`] or decoded
//! from valid bytes, so every instance is already in canonical form: changes
//! are sorted by path, no path appears twice and no parent appears twice. The
//! byte layout is in `docs/encoding.md`.

use std::error::Error;
use std::fmt;

use crate::encoding::{DecodeError, KIND_CHANGESET, Reader, Writer};
use crate::id::BlobId;
use crate::path::RepoPath;
use crate::tree::FileMode;

pub use crate::id::ChangesetId;

/// Tag byte of a deletion. It continues the numbering of [`FileMode`].
const DELETE_TAG: u8 = 3;

/// One path touched by a changeset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Create the path, or replace what is there, with this content.
    Upsert {
        path: RepoPath,
        blob: BlobId,
        mode: FileMode,
    },
    /// Remove the path.
    Delete { path: RepoPath },
}

impl Change {
    pub fn path(&self) -> &RepoPath {
        match self {
            Self::Upsert { path, .. } | Self::Delete { path } => path,
        }
    }
}

/// Why a set of changeset fields was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangesetError {
    /// The same parent was listed twice.
    DuplicateParent(ChangesetId),
    /// The same path was changed twice.
    DuplicatePath(RepoPath),
}

impl fmt::Display for ChangesetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateParent(id) => write!(f, "parent {id} is listed twice"),
            Self::DuplicatePath(path) => write!(f, "path {path} is changed twice"),
        }
    }
}

impl Error for ChangesetError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changeset {
    parents: Vec<ChangesetId>,
    changes: Vec<Change>,
    author: String,
    message: String,
    timestamp_secs: i64,
}

impl Changeset {
    /// Build a changeset. `parents[0]` is the diff base, and any further
    /// parents are merge parents. Order of `parents` is kept, since it matters.
    /// `changes` may be given in any order and is sorted by path.
    pub fn new(
        parents: Vec<ChangesetId>,
        mut changes: Vec<Change>,
        author: String,
        message: String,
        timestamp_secs: i64,
    ) -> Result<Self, ChangesetError> {
        for (i, parent) in parents.iter().enumerate() {
            if parents[..i].contains(parent) {
                return Err(ChangesetError::DuplicateParent(*parent));
            }
        }
        changes.sort_by(|a, b| a.path().cmp(b.path()));
        if let Some(pair) = changes.windows(2).find(|w| w[0].path() == w[1].path()) {
            return Err(ChangesetError::DuplicatePath(pair[0].path().clone()));
        }
        Ok(Self {
            parents,
            changes,
            author,
            message,
            timestamp_secs,
        })
    }

    pub fn parents(&self) -> &[ChangesetId] {
        &self.parents
    }

    /// The parent this changeset's changes are relative to, if any.
    pub fn first_parent(&self) -> Option<&ChangesetId> {
        self.parents.first()
    }

    /// Changes in canonical order, sorted by path.
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }

    pub fn author(&self) -> &str {
        &self.author
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    /// Seconds since the Unix epoch.
    pub fn timestamp_secs(&self) -> i64 {
        self.timestamp_secs
    }

    /// The canonical encoding, which is what the changeset's ID hashes.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::with_header(KIND_CHANGESET);
        w.varint(self.parents.len() as u64);
        for parent in &self.parents {
            w.id(parent.as_bytes());
        }
        w.varint(self.changes.len() as u64);
        for change in &self.changes {
            match change {
                Change::Upsert { path, blob, mode } => {
                    w.str(path.as_str()).u8(mode.tag()).id(blob.as_bytes());
                }
                Change::Delete { path } => {
                    w.str(path.as_str()).u8(DELETE_TAG);
                }
            }
        }
        w.str(&self.author)
            .str(&self.message)
            .i64(self.timestamp_secs);
        w.finish()
    }

    /// Decode a changeset, rejecting anything that is not in canonical form.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Reader::with_header(bytes, KIND_CHANGESET)?;

        let parent_count = r.varint()?;
        let mut parents: Vec<ChangesetId> = Vec::new();
        for _ in 0..parent_count {
            let parent = ChangesetId::from_bytes(r.id()?);
            if parents.contains(&parent) {
                return Err(DecodeError::InvalidValue { field: "parents" });
            }
            parents.push(parent);
        }

        let change_count = r.varint()?;
        let mut changes: Vec<Change> = Vec::new();
        for _ in 0..change_count {
            let path = RepoPath::new(r.str()?)?;
            if changes.last().is_some_and(|prev| *prev.path() >= path) {
                return Err(DecodeError::NotCanonicalOrder { field: "changes" });
            }
            let tag = r.u8()?;
            let change = match (FileMode::from_tag(tag), tag) {
                (Some(mode), _) => Change::Upsert {
                    path,
                    blob: BlobId::from_bytes(r.id()?),
                    mode,
                },
                (None, DELETE_TAG) => Change::Delete { path },
                _ => {
                    return Err(DecodeError::UnknownTag {
                        field: "change",
                        tag,
                    });
                }
            };
            changes.push(change);
        }

        let author = r.str()?.to_owned();
        let message = r.str()?.to_owned();
        let timestamp_secs = r.i64()?;
        r.finish()?;
        Ok(Self {
            parents,
            changes,
            author,
            message,
            timestamp_secs,
        })
    }

    /// The changeset's ID: the hash of its canonical encoding.
    pub fn id(&self) -> ChangesetId {
        ChangesetId::of_encoded(&self.encode())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::ID_LEN;

    fn path(s: &str) -> RepoPath {
        RepoPath::new(s).unwrap()
    }

    fn upsert(p: &str, content: &str) -> Change {
        Change::Upsert {
            path: path(p),
            blob: BlobId::of(content.as_bytes()),
            mode: FileMode::Regular,
        }
    }

    fn delete(p: &str) -> Change {
        Change::Delete { path: path(p) }
    }

    fn parent(n: u8) -> ChangesetId {
        ChangesetId::from_bytes([n; ID_LEN])
    }

    fn make(parents: Vec<ChangesetId>, changes: Vec<Change>) -> Changeset {
        Changeset::new(
            parents,
            changes,
            "Ada <ada@example.com>".to_owned(),
            "Add things".to_owned(),
            1_700_000_000,
        )
        .unwrap()
    }

    fn sample() -> Changeset {
        make(
            vec![parent(1), parent(2)],
            vec![
                upsert("src/lib.rs", "lib"),
                delete("old.txt"),
                Change::Upsert {
                    path: path("run.sh"),
                    blob: BlobId::of(b"#!/bin/sh"),
                    mode: FileMode::Executable,
                },
            ],
        )
    }

    #[test]
    fn minimal_layout() {
        let cs = Changeset::new(vec![], vec![], String::new(), String::new(), 0).unwrap();
        // header, 0 parents, 0 changes, empty author, empty message, 8-byte time
        let mut expected = vec![KIND_CHANGESET, 1, 0, 0, 0, 0];
        expected.extend_from_slice(&[0; 8]);
        assert_eq!(cs.encode(), expected);
    }

    #[test]
    fn layout_with_each_kind_of_change() {
        let blob = BlobId::from_bytes([0x33; ID_LEN]);
        let cs = Changeset::new(
            vec![parent(9)],
            vec![
                Change::Delete { path: path("d") },
                Change::Upsert {
                    path: path("u"),
                    blob,
                    mode: FileMode::Symlink,
                },
            ],
            "me".to_owned(),
            "hi".to_owned(),
            -1,
        )
        .unwrap();

        let mut expected = vec![KIND_CHANGESET, 1];
        expected.push(1); // one parent
        expected.extend_from_slice(&[9; ID_LEN]);
        expected.push(2); // two changes, sorted: d then u
        expected.extend_from_slice(&[1, b'd', 3]);
        expected.extend_from_slice(&[1, b'u', 2]);
        expected.extend_from_slice(&[0x33; ID_LEN]);
        expected.extend_from_slice(&[2, b'm', b'e']);
        expected.extend_from_slice(&[2, b'h', b'i']);
        expected.extend_from_slice(&[0xff; 8]);
        assert_eq!(cs.encode(), expected);
    }

    #[test]
    fn round_trips() {
        let cs = sample();
        let bytes = cs.encode();
        let decoded = Changeset::decode(&bytes).unwrap();
        assert_eq!(decoded, cs);
        assert_eq!(decoded.encode(), bytes);
        assert_eq!(decoded.id(), cs.id());
    }

    #[test]
    fn root_and_merge_changesets_round_trip() {
        let root = make(vec![], vec![upsert("a", "1")]);
        assert_eq!(root.first_parent(), None);
        assert_eq!(Changeset::decode(&root.encode()).unwrap(), root);

        let merge = sample();
        assert_eq!(merge.first_parent(), Some(&parent(1)));
        assert_eq!(merge.parents(), [parent(1), parent(2)]);
    }

    #[test]
    fn timestamps_round_trip_including_negative_and_extremes() {
        for ts in [0, 1, -1, i64::MIN, i64::MAX, 1_700_000_000] {
            let cs = Changeset::new(vec![], vec![], "a".into(), "m".into(), ts).unwrap();
            let decoded = Changeset::decode(&cs.encode()).unwrap();
            assert_eq!(decoded.timestamp_secs(), ts);
        }
    }

    #[test]
    fn non_ascii_text_round_trips() {
        let cs = Changeset::new(
            vec![],
            vec![],
            "Zoë <zoe@example.com>".into(),
            "Fix 日本語 handling 🚀\n\nLong body.".into(),
            5,
        )
        .unwrap();
        let decoded = Changeset::decode(&cs.encode()).unwrap();
        assert_eq!(decoded.author(), "Zoë <zoe@example.com>");
        assert_eq!(decoded.message(), "Fix 日本語 handling 🚀\n\nLong body.");
    }

    #[test]
    fn change_order_does_not_matter() {
        let a = make(
            vec![parent(1)],
            vec![upsert("b", "1"), delete("a"), upsert("c", "2")],
        );
        let b = make(
            vec![parent(1)],
            vec![upsert("c", "2"), upsert("b", "1"), delete("a")],
        );
        assert_eq!(a, b);
        assert_eq!(a.encode(), b.encode());
        assert_eq!(a.id(), b.id());
        let order: Vec<&str> = a.changes().iter().map(|c| c.path().as_str()).collect();
        assert_eq!(order, ["a", "b", "c"]);
    }

    #[test]
    fn paths_sort_bytewise_on_the_whole_path() {
        // '.' (0x2e) sorts before '/' (0x2f), so `a.b` comes before `a/b`.
        let cs = make(vec![], vec![upsert("a/b", "1"), upsert("a.b", "2")]);
        let order: Vec<&str> = cs.changes().iter().map(|c| c.path().as_str()).collect();
        assert_eq!(order, ["a.b", "a/b"]);
        assert_eq!(Changeset::decode(&cs.encode()).unwrap(), cs);
    }

    #[test]
    fn parent_order_matters() {
        let ab = make(vec![parent(1), parent(2)], vec![]);
        let ba = make(vec![parent(2), parent(1)], vec![]);
        assert_ne!(ab.id(), ba.id());
        assert_eq!(ba.first_parent(), Some(&parent(2)));
    }

    #[test]
    fn rejects_duplicate_parents_and_paths() {
        assert_eq!(
            Changeset::new(
                vec![parent(1), parent(2), parent(1)],
                vec![],
                String::new(),
                String::new(),
                0
            ),
            Err(ChangesetError::DuplicateParent(parent(1)))
        );
        assert_eq!(
            Changeset::new(
                vec![],
                vec![upsert("a", "1"), delete("a")],
                String::new(),
                String::new(),
                0
            ),
            Err(ChangesetError::DuplicatePath(path("a")))
        );
    }

    #[test]
    fn id_changes_with_every_field() {
        let base = sample();
        let id = base.id();
        let rebuild = |parents: Vec<ChangesetId>,
                       changes: Vec<Change>,
                       author: &str,
                       message: &str,
                       ts: i64| {
            Changeset::new(parents, changes, author.into(), message.into(), ts)
                .unwrap()
                .id()
        };
        let parents = base.parents().to_vec();
        let changes = base.changes().to_vec();
        let (author, message, ts) = (base.author(), base.message(), base.timestamp_secs());

        assert_eq!(
            rebuild(parents.clone(), changes.clone(), author, message, ts),
            id
        );
        assert_ne!(
            rebuild(vec![parent(1)], changes.clone(), author, message, ts),
            id
        );
        assert_ne!(
            rebuild(parents.clone(), changes[1..].to_vec(), author, message, ts),
            id
        );
        assert_ne!(
            rebuild(parents.clone(), changes.clone(), "Bob", message, ts),
            id
        );
        assert_ne!(
            rebuild(parents.clone(), changes.clone(), author, "other", ts),
            id
        );
        assert_ne!(
            rebuild(parents.clone(), changes.clone(), author, message, ts + 1),
            id
        );
    }

    #[test]
    fn mode_and_blob_are_part_of_a_change() {
        let regular = make(vec![], vec![upsert("f", "x")]);
        let exec = make(
            vec![],
            vec![Change::Upsert {
                path: path("f"),
                blob: BlobId::of(b"x"),
                mode: FileMode::Executable,
            }],
        );
        let other_blob = make(vec![], vec![upsert("f", "y")]);
        assert_ne!(regular.id(), exec.id());
        assert_ne!(regular.id(), other_blob.id());
    }

    #[test]
    fn every_truncation_is_an_error() {
        let bytes = sample().encode();
        for len in 0..bytes.len() {
            assert!(
                Changeset::decode(&bytes[..len]).is_err(),
                "prefix of {len} bytes decoded"
            );
        }
    }

    #[test]
    fn trailing_bytes_are_rejected() {
        let mut bytes = sample().encode();
        bytes.push(0);
        assert_eq!(
            Changeset::decode(&bytes),
            Err(DecodeError::TrailingBytes { extra: 1 })
        );
    }

    #[test]
    fn a_tree_is_not_a_changeset() {
        let tree_bytes = crate::tree::Tree::new().encode();
        assert!(matches!(
            Changeset::decode(&tree_bytes),
            Err(DecodeError::WrongKind { .. })
        ));
    }

    /// Hand-assemble a changeset so tests can break rules the encoder keeps.
    fn raw(parents: &[u8], changes: &[(&str, u8)]) -> Vec<u8> {
        let mut w = Writer::with_header(KIND_CHANGESET);
        w.varint(parents.len() as u64);
        for p in parents {
            w.id(&[*p; ID_LEN]);
        }
        w.varint(changes.len() as u64);
        for (p, tag) in changes {
            w.str(p).u8(*tag);
            if *tag != DELETE_TAG {
                w.id(&[5; ID_LEN]);
            }
        }
        w.str("a").str("m").i64(0);
        w.finish()
    }

    #[test]
    fn decoder_rejects_what_the_constructor_would() {
        assert!(Changeset::decode(&raw(&[1, 2], &[("a", 0), ("b", 3)])).is_ok());

        assert_eq!(
            Changeset::decode(&raw(&[1, 1], &[])),
            Err(DecodeError::InvalidValue { field: "parents" })
        );
        let unordered = DecodeError::NotCanonicalOrder { field: "changes" };
        assert_eq!(
            Changeset::decode(&raw(&[], &[("b", 0), ("a", 0)])),
            Err(unordered.clone())
        );
        assert_eq!(
            Changeset::decode(&raw(&[], &[("a", 0), ("a", 3)])),
            Err(unordered.clone())
        );
        assert_eq!(
            Changeset::decode(&raw(&[], &[("a/b", 0), ("a.b", 0)])),
            Err(unordered)
        );
    }

    #[test]
    fn decoder_rejects_unknown_tags_and_bad_paths() {
        assert_eq!(
            Changeset::decode(&raw(&[], &[("a", 4)])),
            Err(DecodeError::UnknownTag {
                field: "change",
                tag: 4
            })
        );
        for bad in ["", "/a", "a/", "a//b", "a/../b", ".", "a\0"] {
            assert!(
                matches!(
                    Changeset::decode(&raw(&[], &[(bad, 3)])),
                    Err(DecodeError::InvalidPath(_))
                ),
                "path {bad:?}"
            );
        }
    }

    #[test]
    fn claimed_counts_larger_than_the_data_fail_fast() {
        let mut w = Writer::with_header(KIND_CHANGESET);
        w.varint(u64::MAX);
        assert_eq!(
            Changeset::decode(&w.finish()),
            Err(DecodeError::UnexpectedEof)
        );
        let mut w = Writer::with_header(KIND_CHANGESET);
        w.varint(0).varint(u64::MAX);
        assert_eq!(
            Changeset::decode(&w.finish()),
            Err(DecodeError::UnexpectedEof)
        );
    }
}
