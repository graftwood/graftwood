//! Property tests for the data model.
//!
//! The central invariant is canonical form: anything that decodes must
//! re-encode to exactly the bytes it came from, so an object has one encoding
//! and one ID. The tests also check that decoders never panic on hostile input.

use graftwood_core::encoding::{Reader, Writer};
use graftwood_core::integrity::{open_blob_frame, verify_blob, verify_changeset, verify_tree};
use graftwood_core::{
    BlobId, Change, Changeset, ChangesetId, FileMode, Name, RepoId, RepoPath, Tree, TreeEntry,
    TreeId, frame,
};
use proptest::prelude::*;

fn name_strategy() -> impl Strategy<Value = Name> {
    // The first character is never `.`, so `.` and `..` cannot occur.
    "[a-z0-9_é日本][a-z0-9._é日本 -]{0,19}".prop_map(|s| Name::new(&s).unwrap())
}

fn path_strategy() -> impl Strategy<Value = RepoPath> {
    prop::collection::vec(name_strategy(), 1..5).prop_map(|names| {
        let parts: Vec<&str> = names.iter().map(Name::as_str).collect();
        RepoPath::new(&parts.join("/")).unwrap()
    })
}

fn blob_id() -> impl Strategy<Value = BlobId> {
    prop::array::uniform32(any::<u8>()).prop_map(BlobId::from_bytes)
}

fn tree_id() -> impl Strategy<Value = TreeId> {
    prop::array::uniform32(any::<u8>()).prop_map(TreeId::from_bytes)
}

fn changeset_id() -> impl Strategy<Value = ChangesetId> {
    prop::array::uniform32(any::<u8>()).prop_map(ChangesetId::from_bytes)
}

fn mode() -> impl Strategy<Value = FileMode> {
    prop_oneof![
        Just(FileMode::Regular),
        Just(FileMode::Executable),
        Just(FileMode::Symlink),
    ]
}

fn tree_entry() -> impl Strategy<Value = TreeEntry> {
    prop_oneof![
        (blob_id(), mode()).prop_map(|(blob, mode)| TreeEntry::File { blob, mode }),
        tree_id().prop_map(TreeEntry::Dir),
    ]
}

/// Entries with unique names, in an arbitrary order.
fn tree_entries() -> impl Strategy<Value = Vec<(Name, TreeEntry)>> {
    prop::collection::btree_map(name_strategy(), tree_entry(), 0..12)
        .prop_map(|map| map.into_iter().collect())
}

fn tree_strategy() -> impl Strategy<Value = Tree> {
    tree_entries().prop_map(Tree::from_iter)
}

fn change() -> impl Strategy<Value = Option<(BlobId, FileMode)>> {
    prop::option::of((blob_id(), mode()))
}

/// Changes with unique paths.
fn changes() -> impl Strategy<Value = Vec<Change>> {
    prop::collection::btree_map(path_strategy(), change(), 0..10).prop_map(|map| {
        map.into_iter()
            .map(|(path, kind)| match kind {
                Some((blob, mode)) => Change::Upsert { path, blob, mode },
                None => Change::Delete { path },
            })
            .collect()
    })
}

fn parents() -> impl Strategy<Value = Vec<ChangesetId>> {
    prop::collection::vec(changeset_id(), 0..4).prop_map(|ids| {
        let mut unique = Vec::new();
        for id in ids {
            if !unique.contains(&id) {
                unique.push(id);
            }
        }
        unique
    })
}

fn changeset_strategy() -> impl Strategy<Value = Changeset> {
    (
        parents(),
        changes(),
        any::<String>(),
        any::<String>(),
        any::<i64>(),
    )
        .prop_map(|(parents, changes, author, message, ts)| {
            Changeset::new(parents, changes, author, message, ts).unwrap()
        })
}

/// Bytes that compress well, and arbitrary bytes that mostly do not.
fn content_strategy() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        prop::collection::vec(any::<u8>(), 0..4096),
        (prop::collection::vec(any::<u8>(), 1..16), 1..400usize)
            .prop_map(|(pattern, times)| pattern.repeat(times)),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    // ----- varints -----

    #[test]
    fn varint_round_trips(value in any::<u64>()) {
        let mut w = Writer::default();
        w.varint(value);
        let bytes = w.finish();
        prop_assert!(bytes.len() <= 10);
        let mut r = Reader::new(&bytes);
        prop_assert_eq!(r.varint(), Ok(value));
        prop_assert_eq!(r.finish(), Ok(()));
    }

    #[test]
    fn varint_decoding_is_canonical(bytes in prop::collection::vec(any::<u8>(), 0..14)) {
        let mut r = Reader::new(&bytes);
        if let Ok(value) = r.varint() {
            let consumed = bytes.len() - r.remaining();
            let mut w = Writer::default();
            w.varint(value);
            prop_assert_eq!(w.finish(), bytes[..consumed].to_vec());
        }
    }

    // ----- ids -----

    #[test]
    fn id_hex_round_trips(bytes in prop::array::uniform32(any::<u8>())) {
        let id = BlobId::from_bytes(bytes);
        let text = id.to_hex();
        prop_assert_eq!(text.len(), 64);
        prop_assert!(text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
        prop_assert_eq!(BlobId::from_hex(&text), Ok(id));
    }

    #[test]
    fn id_parsing_never_panics_and_is_canonical(text in any::<String>()) {
        if let Ok(id) = BlobId::from_hex(&text) {
            prop_assert_eq!(id.to_hex(), text);
        }
    }

    // ----- paths -----

    #[test]
    fn path_parsing_never_panics_and_is_consistent(text in any::<String>()) {
        if let Ok(path) = RepoPath::new(&text) {
            prop_assert_eq!(path.as_str(), text.as_str());
            prop_assert!(!path.as_str().contains('\0'));
            prop_assert!(path.as_str().len() <= graftwood_core::path::MAX_PATH_LEN);
            for component in path.components() {
                prop_assert!(Name::new(component).is_ok(), "component {:?}", component);
            }
            let rejoined: Vec<&str> = path.components().collect();
            prop_assert_eq!(rejoined.join("/"), text);
            prop_assert_eq!(path.depth(), path.components().count());
        }
    }

    #[test]
    fn generated_paths_decompose(path in path_strategy()) {
        prop_assert_eq!(RepoPath::new(path.as_str()), Ok(path.clone()));
        match path.parent() {
            Some(parent) => {
                let leaf = Name::new(path.file_name()).unwrap();
                prop_assert_eq!(parent.join(&leaf), Ok(path.clone()));
                prop_assert_eq!(parent.depth() + 1, path.depth());
            }
            None => prop_assert_eq!(path.depth(), 1),
        }
    }

    #[test]
    fn repo_id_parsing_never_panics_and_is_consistent(text in any::<String>()) {
        if let Ok(id) = RepoId::new(&text) {
            prop_assert_eq!(id.as_str(), text.as_str());
            prop_assert!(text.len() <= graftwood_core::repo::MAX_REPO_ID_LEN);
            let allowed = text.bytes().all(|b| {
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
            });
            prop_assert!(allowed);

        }
    }

    // ----- trees -----

    #[test]
    fn tree_round_trips(tree in tree_strategy()) {
        let bytes = tree.encode();
        let decoded = Tree::decode(&bytes).unwrap();
        prop_assert_eq!(&decoded, &tree);
        prop_assert_eq!(decoded.encode(), bytes.clone());
        prop_assert_eq!(tree.id(), TreeId::of_encoded(&bytes));
    }

    #[test]
    fn tree_id_ignores_insertion_order(entries in tree_entries()) {
        let forward = Tree::from_iter(entries.clone());
        let mut reversed = Tree::new();
        for (name, entry) in entries.into_iter().rev() {
            reversed.insert(name, entry);
        }
        prop_assert_eq!(forward.encode(), reversed.encode());
        prop_assert_eq!(forward.id(), reversed.id());
    }

    #[test]
    fn different_trees_have_different_ids(a in tree_strategy(), b in tree_strategy()) {
        prop_assert_eq!(a == b, a.id() == b.id());
    }

    #[test]
    fn tree_decoding_is_canonical(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        if let Ok(tree) = Tree::decode(&bytes) {
            prop_assert_eq!(tree.encode(), bytes);
        }
    }

    #[test]
    fn mutated_trees_never_decode_to_a_different_encoding(
        tree in tree_strategy(),
        index in any::<prop::sample::Index>(),
        flip in 1u8..=255,
    ) {
        let mut bytes = tree.encode();
        let i = index.index(bytes.len());
        bytes[i] ^= flip;
        if let Ok(decoded) = Tree::decode(&bytes) {
            prop_assert_eq!(decoded.encode(), bytes);
        }
    }

    #[test]
    fn truncated_trees_never_decode(tree in tree_strategy(), cut in any::<prop::sample::Index>()) {
        let bytes = tree.encode();
        let len = cut.index(bytes.len());
        prop_assert!(Tree::decode(&bytes[..len]).is_err());
    }

    // ----- changesets -----

    #[test]
    fn changeset_round_trips(cs in changeset_strategy()) {
        let bytes = cs.encode();
        let decoded = Changeset::decode(&bytes).unwrap();
        prop_assert_eq!(&decoded, &cs);
        prop_assert_eq!(decoded.encode(), bytes.clone());
        prop_assert_eq!(cs.id(), ChangesetId::of_encoded(&bytes));
    }

    #[test]
    fn changeset_id_ignores_change_order(
        parents in parents(),
        changes in changes(),
        author in any::<String>(),
        message in any::<String>(),
        ts in any::<i64>(),
    ) {
        let mut reversed = changes.clone();
        reversed.reverse();
        let a = Changeset::new(parents.clone(), changes, author.clone(), message.clone(), ts).unwrap();
        let b = Changeset::new(parents, reversed, author, message, ts).unwrap();
        prop_assert_eq!(a.encode(), b.encode());
        prop_assert_eq!(a.id(), b.id());
    }

    #[test]
    fn changeset_changes_come_out_sorted(cs in changeset_strategy()) {
        let paths: Vec<&RepoPath> = cs.changes().iter().map(Change::path).collect();
        for pair in paths.windows(2) {
            prop_assert!(pair[0] < pair[1]);
        }
    }

    #[test]
    fn changeset_decoding_is_canonical(bytes in prop::collection::vec(any::<u8>(), 0..300)) {
        if let Ok(cs) = Changeset::decode(&bytes) {
            prop_assert_eq!(cs.encode(), bytes);
        }
    }

    #[test]
    fn mutated_changesets_never_decode_to_a_different_encoding(
        cs in changeset_strategy(),
        index in any::<prop::sample::Index>(),
        flip in 1u8..=255,
    ) {
        let mut bytes = cs.encode();
        let i = index.index(bytes.len());
        bytes[i] ^= flip;
        if let Ok(decoded) = Changeset::decode(&bytes) {
            prop_assert_eq!(decoded.encode(), bytes);
        }
    }

    #[test]
    fn truncated_changesets_never_decode(
        cs in changeset_strategy(),
        cut in any::<prop::sample::Index>(),
    ) {
        let bytes = cs.encode();
        let len = cut.index(bytes.len());
        prop_assert!(Changeset::decode(&bytes[..len]).is_err());
    }

    #[test]
    fn trees_and_changesets_never_decode_as_each_other(
        tree in tree_strategy(),
        cs in changeset_strategy(),
    ) {
        prop_assert!(Changeset::decode(&tree.encode()).is_err());
        prop_assert!(Tree::decode(&cs.encode()).is_err());
    }

    // ----- frames -----

    #[test]
    fn frames_round_trip(content in content_strategy()) {
        let framed = frame::encode(&content).unwrap();
        prop_assert!(framed.len() <= content.len() + 1);
        prop_assert_eq!(frame::decode(&framed).unwrap(), content);
    }

    #[test]
    fn frame_decoding_never_panics_on_random_bytes(
        bytes in prop::collection::vec(any::<u8>(), 0..512),
        codec in 0u8..4,
    ) {
        let mut framed = vec![codec];
        framed.extend_from_slice(&bytes);
        let _ = frame::decode(&framed);
        let _ = frame::decode(&bytes);
    }

    #[test]
    fn mutated_frames_never_panic_and_never_pass_the_id_check(
        content in prop::collection::vec(any::<u8>(), 1..2048),
        index in any::<prop::sample::Index>(),
        flip in 1u8..=255,
    ) {
        let id = BlobId::of(&content);
        let mut framed = frame::encode(&content).unwrap();
        let i = index.index(framed.len());
        framed[i] ^= flip;
        // Whatever the frame decodes to, it must not pass as the original,
        // unless the flip changed nothing that matters (identical content).
        if let Ok(blob) = open_blob_frame(&id, &framed) {
            prop_assert_eq!(blob.content(), content.as_slice());
        }
    }

    // ----- integrity -----

    #[test]
    fn blob_verification_accepts_the_content_and_nothing_else(
        content in prop::collection::vec(any::<u8>(), 1..1024),
        index in any::<prop::sample::Index>(),
        flip in 1u8..=255,
    ) {
        let id = BlobId::of(&content);
        prop_assert!(verify_blob(&id, &content).is_ok());
        let mut bad = content.clone();
        let i = index.index(bad.len());
        bad[i] ^= flip;
        prop_assert!(verify_blob(&id, &bad).is_err());
    }

    #[test]
    fn tree_and_changeset_verification(tree in tree_strategy(), cs in changeset_strategy()) {
        let tree_bytes = tree.encode();
        prop_assert_eq!(verify_tree(&tree.id(), &tree_bytes).unwrap(), tree.clone());
        let cs_bytes = cs.encode();
        prop_assert_eq!(verify_changeset(&cs.id(), &cs_bytes).unwrap(), cs.clone());

        // An ID of one kind never verifies the bytes of another.
        let wrong_kind = TreeId::from_bytes(*cs.id().as_bytes());
        prop_assert!(verify_tree(&wrong_kind, &cs_bytes).is_err());
    }
}
