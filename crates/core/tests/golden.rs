//! Golden test vectors: the exact bytes and IDs of known objects.
//!
//! These pin the on-disk format. If one of these tests fails, an ID or encoding
//! has changed, which breaks every stored object. Do not "fix" it by pasting
//! new values. Either revert the change, or treat it as a format change: bump
//! the format version or the hash context (see `docs/encoding.md`), write an
//! ADR, and only then regenerate the vectors.
//!
//! To see the current values, run
//! `cargo test -p graftwood-core --test golden -- --ignored --nocapture`.

use graftwood_core::encoding::Writer;
use graftwood_core::frame;
use graftwood_core::{
    BlobId, Change, Changeset, ChangesetId, FileMode, Name, RepoPath, Tree, TreeEntry, TreeId,
};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    assert_eq!(text.len() % 2, 0);
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn name(s: &str) -> Name {
    Name::new(s).unwrap()
}

fn path(s: &str) -> RepoPath {
    RepoPath::new(s).unwrap()
}

/// A tree with one of each entry kind.
fn sample_tree() -> Tree {
    Tree::from_iter([
        (
            name("README.md"),
            TreeEntry::File {
                blob: BlobId::of(b"readme"),
                mode: FileMode::Regular,
            },
        ),
        (
            name("run.sh"),
            TreeEntry::File {
                blob: BlobId::of(b"#!/bin/sh\n"),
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
        (name("src"), TreeEntry::Dir(TreeId::from_bytes([0x22; 32]))),
    ])
}

/// A merge changeset touching every kind of change.
fn sample_changeset() -> Changeset {
    Changeset::new(
        vec![
            ChangesetId::from_bytes([0x01; 32]),
            ChangesetId::from_bytes([0x02; 32]),
        ],
        vec![
            Change::Upsert {
                path: path("src/lib.rs"),
                blob: BlobId::of(b"pub fn f() {}\n"),
                mode: FileMode::Regular,
            },
            Change::Upsert {
                path: path("run.sh"),
                blob: BlobId::of(b"#!/bin/sh\n"),
                mode: FileMode::Executable,
            },
            Change::Upsert {
                path: path("link"),
                blob: BlobId::of(b"src"),
                mode: FileMode::Symlink,
            },
            Change::Delete {
                path: path("old.txt"),
            },
        ],
        "Zoë <zoe@example.com>".to_owned(),
        "Merge \u{65e5}\u{672c}\u{8a9e} work\n\nBody text.".to_owned(),
        1_700_000_000,
    )
    .unwrap()
}

fn all_bytes() -> Vec<u8> {
    (0..=255).collect()
}

#[test]
#[ignore = "prints the current vectors, for intentional format changes only"]
fn print_vectors() {
    for (label, content) in [
        ("empty", &b""[..]),
        ("hello", b"hello"),
        ("hello world newline", b"hello world\n"),
        ("single nul", b"\0"),
    ] {
        println!("blob {label}: {}", BlobId::of(content));
    }
    println!("blob all bytes: {}", BlobId::of(&all_bytes()));
    println!("tree empty id: {}", Tree::new().id());
    let tree = sample_tree();
    println!("tree sample encoding: {}", hex(&tree.encode()));
    println!("tree sample id: {}", tree.id());
    let empty = Changeset::new(vec![], vec![], String::new(), String::new(), 0).unwrap();
    println!("changeset empty encoding: {}", hex(&empty.encode()));
    println!("changeset empty id: {}", empty.id());
    let cs = sample_changeset();
    println!("changeset sample encoding: {}", hex(&cs.encode()));
    println!("changeset sample id: {}", cs.id());
    let content = b"abc".repeat(100);
    println!(
        "zstd frame for abc*100: {}",
        hex(&frame::encode(&content).unwrap())
    );
    println!(
        "varint 300, u64::MAX: {} {}",
        hex(Writer::default().varint(300).clone().finish().as_slice()),
        hex(Writer::default()
            .varint(u64::MAX)
            .clone()
            .finish()
            .as_slice())
    );
}

// ---------------------------------------------------------------------------
// Frozen vectors.

#[test]
fn blob_ids() {
    let cases: [(&[u8], &str); 4] = [
        (
            b"",
            "a8906d08fa7ff539ec717614d78209adc2be9612de6b9805d22e6c0d745584ee",
        ),
        (
            b"hello",
            "c010bad33042c658ae360a6fbb79c5bf7088791b73d3d853b64f9269683f3d9e",
        ),
        (
            b"hello world\n",
            "131c661a37f04861bf5e47e7a905f40649e4d7735699328a1b8d92f8e69101c1",
        ),
        (
            b"\0",
            "0e426e18f5552bdfb4fcb9ed5f830882f776d422fe072a1c91f7b97e4ccc2ee8",
        ),
    ];
    for (content, expected) in cases {
        assert_eq!(BlobId::of(content).to_hex(), expected, "{content:?}");
    }
    assert_eq!(
        BlobId::of(&all_bytes()).to_hex(),
        "f2a36137725e12cee833bcb448ba9e0e7c75cafe72b1b8bff571dedc1b2d8d18"
    );
}

#[test]
fn empty_tree() {
    let tree = Tree::new();
    assert_eq!(hex(&tree.encode()), "010100");
    assert_eq!(
        tree.id().to_hex(),
        "f26bca6bedc3ff2e87446e11ad5e36e57a7cf273826c9979e1db520a18c0f505"
    );
}

const SAMPLE_TREE_ENCODING: &str = "01010409524541444d452e6d640081b8b58fd79cdf94dbda28eb756398f58ff7cbefed72e3e2364d6b63cdb427af046c696e6b02f167d48d7574e86fac694005401d922a1605f5b5db777256f0c5076e472834ef0672756e2e7368014653550d061b526a8aa2d9b62b189f83287ff613ca46d5d9ec88ddf2b80d7b1503737263032222222222222222222222222222222222222222222222222222222222222222";

#[test]
fn sample_tree_vector() {
    let tree = sample_tree();
    assert_eq!(hex(&tree.encode()), SAMPLE_TREE_ENCODING);
    assert_eq!(
        tree.id().to_hex(),
        "1f6fc4143d8e52c53546d5a0efe35600c2acf38ca5c3a18717f718d95e1f156c"
    );
    // The frozen bytes decode back to the same tree.
    assert_eq!(Tree::decode(&unhex(SAMPLE_TREE_ENCODING)).unwrap(), tree);
}

#[test]
fn empty_changeset() {
    let cs = Changeset::new(vec![], vec![], String::new(), String::new(), 0).unwrap();
    assert_eq!(hex(&cs.encode()), "0201000000000000000000000000");
    assert_eq!(
        cs.id().to_hex(),
        "874a9fe945a7c8e57065dcc15fa551d343237cb5311d1bd0be5e3157fe2de2a8"
    );
}

const SAMPLE_CHANGESET_ENCODING: &str = "0201020101010101010101010101010101010101010101010101010101010101010101020202020202020202020202020202020202020202020202020202020202020204046c696e6b02912d3bac98b64131b6ae1da77aa82c213d87fb402e0d8c6b9e0727affce0fa2b076f6c642e747874030672756e2e7368014653550d061b526a8aa2d9b62b189f83287ff613ca46d5d9ec88ddf2b80d7b150a7372632f6c69622e7273000d3f1ad2d9f8f723d89c215c4444de69447e49e98ad1b6f3da1a80f94a10f236165a6fc3ab203c7a6f65406578616d706c652e636f6d3e204d6572676520e697a5e69cace8aa9e20776f726b0a0a426f647920746578742e000000006553f100";

#[test]
fn sample_changeset_vector() {
    let cs = sample_changeset();
    assert_eq!(hex(&cs.encode()), SAMPLE_CHANGESET_ENCODING);
    assert_eq!(
        cs.id().to_hex(),
        "c387d0497778f6b48cb37c561388f351b6329f470dafa5590c9bdcc4a22342f5"
    );
    assert_eq!(
        Changeset::decode(&unhex(SAMPLE_CHANGESET_ENCODING)).unwrap(),
        cs
    );
}

#[test]
fn raw_frames_are_exact() {
    assert_eq!(hex(&frame::encode(b"hello").unwrap()), "0068656c6c6f");
    assert_eq!(hex(&frame::encode(b"").unwrap()), "00");
}

/// A zstd frame written by the encoder at the time of writing. Decoding must
/// keep working for it whatever zstd version is linked in later. The compressed
/// bytes themselves are deliberately not asserted, since zstd may change them
/// (ADR 0011).
const KNOWN_ZSTD_FRAME: &str = "01ac0228b52ffd602c0055000018616263010026aa6e08";

#[test]
fn known_zstd_frame_still_decodes() {
    let framed = unhex(KNOWN_ZSTD_FRAME);
    assert_eq!(frame::decode(&framed).unwrap(), b"abc".repeat(100));
}

#[test]
fn varint_vectors() {
    let enc = |v: u64| {
        let mut w = Writer::default();
        w.varint(v);
        hex(&w.finish())
    };
    assert_eq!(enc(0), "00");
    assert_eq!(enc(127), "7f");
    assert_eq!(enc(128), "8001");
    assert_eq!(enc(300), "ac02");
    assert_eq!(enc(u64::MAX), "ffffffffffffffffff01");
}

#[test]
fn id_text_form_is_lowercase_hex() {
    let id = BlobId::of(b"hello");
    assert_eq!(
        id.to_string(),
        "c010bad33042c658ae360a6fbb79c5bf7088791b73d3d853b64f9269683f3d9e"
    );
    assert!(BlobId::from_hex(&id.to_string().to_uppercase()).is_err());
}

/// The same content hashed as each kind of object gives three different IDs.
#[test]
fn kinds_never_collide() {
    let bytes = sample_bytes();
    let blob = *BlobId::of(&bytes).as_bytes();
    let tree = *TreeId::of_encoded(&bytes).as_bytes();
    let changeset = *ChangesetId::of_encoded(&bytes).as_bytes();
    assert!(blob != tree && blob != changeset && tree != changeset);
}

fn sample_bytes() -> Vec<u8> {
    sample_tree().encode()
}
