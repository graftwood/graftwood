//! Trees: immutable directory listings with a canonical encoding.
//!
//! A tree maps names to entries. Entries are kept sorted by name (bytewise on
//! the UTF-8), so a given set of entries always encodes to the same bytes and
//! therefore the same [`TreeId`]. The byte layout is in `docs/encoding.md`.

use std::collections::BTreeMap;

use crate::encoding::{DecodeError, KIND_TREE, Reader, Writer};
use crate::id::{BlobId, TreeId};
use crate::path::Name;

/// What a file entry is, which decides how a client materializes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileMode {
    Regular,
    Executable,
    /// The blob holds the link target as raw bytes.
    Symlink,
}

impl FileMode {
    /// The byte used for this mode in encoded trees and changesets.
    pub const fn tag(self) -> u8 {
        match self {
            Self::Regular => 0,
            Self::Executable => 1,
            Self::Symlink => 2,
        }
    }

    pub const fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            0 => Some(Self::Regular),
            1 => Some(Self::Executable),
            2 => Some(Self::Symlink),
            _ => None,
        }
    }
}

/// Tag byte of a directory entry. It continues the numbering of [`FileMode`].
const DIR_TAG: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TreeEntry {
    File { blob: BlobId, mode: FileMode },
    Dir(TreeId),
}

/// A directory: entries sorted by name, with no duplicates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tree {
    entries: BTreeMap<Name, TreeEntry>,
}

impl Tree {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add or replace an entry, returning the one it replaced.
    pub fn insert(&mut self, name: Name, entry: TreeEntry) -> Option<TreeEntry> {
        self.entries.insert(name, entry)
    }

    pub fn remove(&mut self, name: &str) -> Option<TreeEntry> {
        self.entries.remove(name)
    }

    pub fn get(&self, name: &str) -> Option<&TreeEntry> {
        self.entries.get(name)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Entries in canonical (ascending name) order.
    pub fn iter(&self) -> impl Iterator<Item = (&Name, &TreeEntry)> {
        self.entries.iter()
    }

    /// The canonical encoding, which is what the tree's ID hashes.
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::with_header(KIND_TREE);
        w.varint(self.entries.len() as u64);
        for (name, entry) in &self.entries {
            w.str(name.as_str());
            match entry {
                TreeEntry::File { blob, mode } => w.u8(mode.tag()).id(blob.as_bytes()),
                TreeEntry::Dir(tree) => w.u8(DIR_TAG).id(tree.as_bytes()),
            };
        }
        w.finish()
    }

    /// Decode a tree, rejecting anything that is not in canonical form.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut r = Reader::with_header(bytes, KIND_TREE)?;
        let count = r.varint()?;
        let mut entries = BTreeMap::new();
        let mut previous: Option<Name> = None;
        for _ in 0..count {
            let name = Name::new(r.str()?)?;
            if previous.as_ref().is_some_and(|prev| *prev >= name) {
                return Err(DecodeError::NotCanonicalOrder { field: "entries" });
            }
            let tag = r.u8()?;
            let id = r.id()?;
            let entry = match (FileMode::from_tag(tag), tag) {
                (Some(mode), _) => TreeEntry::File {
                    blob: BlobId::from_bytes(id),
                    mode,
                },
                (None, DIR_TAG) => TreeEntry::Dir(TreeId::from_bytes(id)),
                _ => {
                    return Err(DecodeError::UnknownTag {
                        field: "tree entry",
                        tag,
                    });
                }
            };
            previous = Some(name.clone());
            entries.insert(name, entry);
        }
        r.finish()?;
        Ok(Self { entries })
    }

    /// The tree's ID: the hash of its canonical encoding.
    pub fn id(&self) -> TreeId {
        TreeId::of_encoded(&self.encode())
    }
}

impl FromIterator<(Name, TreeEntry)> for Tree {
    fn from_iter<I: IntoIterator<Item = (Name, TreeEntry)>>(iter: I) -> Self {
        Self {
            entries: iter.into_iter().collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::ID_LEN;

    fn name(s: &str) -> Name {
        Name::new(s).unwrap()
    }

    fn file(content: &str) -> TreeEntry {
        TreeEntry::File {
            blob: BlobId::of(content.as_bytes()),
            mode: FileMode::Regular,
        }
    }

    fn sample() -> Tree {
        Tree::from_iter([
            (name("README.md"), file("readme")),
            (
                name("run.sh"),
                TreeEntry::File {
                    blob: BlobId::of(b"#!/bin/sh"),
                    mode: FileMode::Executable,
                },
            ),
            (
                name("link"),
                TreeEntry::File {
                    blob: BlobId::of(b"README.md"),
                    mode: FileMode::Symlink,
                },
            ),
            (name("src"), TreeEntry::Dir(TreeId::of_encoded(b"src tree"))),
        ])
    }

    #[test]
    fn empty_tree_encoding_is_fixed() {
        assert_eq!(Tree::new().encode(), [KIND_TREE, 1, 0]);
        assert!(Tree::new().is_empty());
    }

    #[test]
    fn single_entry_layout() {
        let blob = BlobId::from_bytes([0x11; ID_LEN]);
        let tree = Tree::from_iter([(
            name("a"),
            TreeEntry::File {
                blob,
                mode: FileMode::Executable,
            },
        )]);
        let mut expected = vec![KIND_TREE, 1, 1, 1, b'a', 1];
        expected.extend_from_slice(&[0x11; ID_LEN]);
        assert_eq!(tree.encode(), expected);

        let dir = Tree::from_iter([(
            name("d"),
            TreeEntry::Dir(TreeId::from_bytes([0x22; ID_LEN])),
        )]);
        let mut expected = vec![KIND_TREE, 1, 1, 1, b'd', 3];
        expected.extend_from_slice(&[0x22; ID_LEN]);
        assert_eq!(dir.encode(), expected);
    }

    #[test]
    fn round_trips() {
        let tree = sample();
        let bytes = tree.encode();
        let decoded = Tree::decode(&bytes).unwrap();
        assert_eq!(decoded, tree);
        assert_eq!(decoded.encode(), bytes);
        assert_eq!(decoded.id(), tree.id());
    }

    #[test]
    fn insertion_order_does_not_matter() {
        let forward = sample();
        let mut reversed = Tree::new();
        let mut entries: Vec<_> = forward.iter().map(|(n, e)| (n.clone(), *e)).collect();
        entries.reverse();
        for (n, e) in entries {
            reversed.insert(n, e);
        }
        assert_eq!(forward.encode(), reversed.encode());
        assert_eq!(forward.id(), reversed.id());
    }

    #[test]
    fn entries_are_sorted_bytewise() {
        let tree = Tree::from_iter([
            (name("b"), file("1")),
            (name("B"), file("2")),
            (name("a.b"), file("3")),
            (name("a"), file("4")),
        ]);
        let names: Vec<&str> = tree.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["B", "a", "a.b", "b"]);
    }

    #[test]
    fn id_changes_with_any_difference() {
        let base = sample();
        let id = base.id();

        let mut other = base.clone();
        other.insert(name("README.md"), file("different"));
        assert_ne!(other.id(), id);

        let mut other = base.clone();
        other.insert(
            name("run.sh"),
            TreeEntry::File {
                blob: BlobId::of(b"#!/bin/sh"),
                mode: FileMode::Regular,
            },
        );
        assert_ne!(other.id(), id, "mode is part of the identity");

        let mut other = base.clone();
        other.remove("link");
        assert_ne!(other.id(), id);

        let mut other = base.clone();
        other.insert(name("extra"), file("x"));
        assert_ne!(other.id(), id);

        assert_ne!(Tree::new().id(), id);
    }

    #[test]
    fn id_is_the_hash_of_the_encoding() {
        let tree = sample();
        assert_eq!(tree.id(), TreeId::of_encoded(&tree.encode()));
    }

    #[test]
    fn lookup_and_remove() {
        let mut tree = sample();
        assert_eq!(tree.len(), 4);
        assert_eq!(tree.get("README.md"), Some(&file("readme")));
        assert_eq!(tree.get("missing"), None);
        assert_eq!(tree.remove("README.md"), Some(file("readme")));
        assert_eq!(tree.remove("README.md"), None);
        assert_eq!(tree.len(), 3);
    }

    #[test]
    fn every_truncation_is_an_error() {
        let bytes = sample().encode();
        for len in 0..bytes.len() {
            assert!(
                Tree::decode(&bytes[..len]).is_err(),
                "prefix of {len} bytes decoded"
            );
        }
    }

    #[test]
    fn trailing_bytes_are_rejected() {
        let mut bytes = sample().encode();
        bytes.push(0);
        assert_eq!(
            Tree::decode(&bytes),
            Err(DecodeError::TrailingBytes { extra: 1 })
        );
    }

    #[test]
    fn header_mismatches_are_rejected() {
        let mut bytes = sample().encode();
        bytes[0] = 2;
        assert_eq!(
            Tree::decode(&bytes),
            Err(DecodeError::WrongKind {
                expected: KIND_TREE,
                found: 2
            })
        );
        let mut bytes = sample().encode();
        bytes[1] = 9;
        assert_eq!(
            Tree::decode(&bytes),
            Err(DecodeError::UnsupportedVersion { found: 9 })
        );
    }

    /// Hand-assemble a tree body so tests can break the rules the encoder
    /// would never break.
    fn raw_tree(entries: &[(&str, u8)]) -> Vec<u8> {
        let mut w = Writer::with_header(KIND_TREE);
        w.varint(entries.len() as u64);
        for (name, tag) in entries {
            w.str(name).u8(*tag).id(&[7; ID_LEN]);
        }
        w.finish()
    }

    #[test]
    fn unsorted_and_duplicate_entries_are_rejected() {
        assert!(Tree::decode(&raw_tree(&[("a", 0), ("b", 0)])).is_ok());
        let not_sorted = DecodeError::NotCanonicalOrder { field: "entries" };
        assert_eq!(
            Tree::decode(&raw_tree(&[("b", 0), ("a", 0)])),
            Err(not_sorted.clone())
        );
        assert_eq!(
            Tree::decode(&raw_tree(&[("a", 0), ("a", 0)])),
            Err(not_sorted.clone())
        );
        // Uppercase sorts before lowercase, so this one is out of order.
        assert_eq!(
            Tree::decode(&raw_tree(&[("a", 0), ("B", 0)])),
            Err(not_sorted)
        );
    }

    #[test]
    fn unknown_tags_are_rejected() {
        assert_eq!(
            Tree::decode(&raw_tree(&[("a", 4)])),
            Err(DecodeError::UnknownTag {
                field: "tree entry",
                tag: 4
            })
        );
        assert!(Tree::decode(&raw_tree(&[("a", 255)])).is_err());
    }

    #[test]
    fn invalid_names_are_rejected() {
        for bad in ["", ".", "..", "a/b", "a\0b"] {
            assert!(
                matches!(
                    Tree::decode(&raw_tree(&[(bad, 0)])),
                    Err(DecodeError::InvalidPath(_))
                ),
                "name {bad:?}"
            );
        }
    }

    #[test]
    fn non_canonical_count_is_rejected() {
        let mut bytes = vec![KIND_TREE, 1, 0x80, 0x00];
        assert_eq!(Tree::decode(&bytes), Err(DecodeError::NonCanonicalVarint));
        bytes.truncate(2);
        assert_eq!(Tree::decode(&bytes), Err(DecodeError::UnexpectedEof));
    }

    #[test]
    fn count_larger_than_the_data_fails_fast() {
        let mut w = Writer::with_header(KIND_TREE);
        w.varint(u64::MAX);
        assert_eq!(Tree::decode(&w.finish()), Err(DecodeError::UnexpectedEof));
    }

    #[test]
    fn invalid_utf8_names_are_rejected() {
        let mut w = Writer::with_header(KIND_TREE);
        w.varint(1).bytes(&[0xff, 0xfe]).u8(0).id(&[0; ID_LEN]);
        assert_eq!(Tree::decode(&w.finish()), Err(DecodeError::InvalidUtf8));
    }

    #[test]
    fn file_mode_tags_round_trip() {
        for mode in [FileMode::Regular, FileMode::Executable, FileMode::Symlink] {
            assert_eq!(FileMode::from_tag(mode.tag()), Some(mode));
        }
        assert_eq!(FileMode::from_tag(3), None);
    }
}
