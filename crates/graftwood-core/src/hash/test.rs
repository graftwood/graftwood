//! Checks that ids are built from exactly the bytes the format prescribes.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use graftwood_proto::ObjectKind;

use super::object_id;

fn digest(input: &[u8]) -> [u8; 32] {
    *blake3::hash(input).as_bytes()
}

#[test]
fn hashes_the_kind_name_length_nul_and_payload() {
    let id = object_id(ObjectKind::Blob, b"hello\n");
    assert_eq!(id.as_bytes(), &digest(b"blob 6\0hello\n"));
}

#[test]
fn an_empty_payload_still_carries_a_header() {
    let id = object_id(ObjectKind::Tree, b"");
    assert_eq!(id.as_bytes(), &digest(b"tree 0\0"));
}

#[test]
fn lengths_are_written_without_padding() {
    let payload = vec![7_u8; 1234];
    let mut input = b"changeset 1234\0".to_vec();
    input.extend_from_slice(&payload);
    assert_eq!(
        object_id(ObjectKind::Changeset, &payload).as_bytes(),
        &digest(&input)
    );
}

#[test]
fn different_kinds_never_share_an_id_for_the_same_bytes() {
    let blob = object_id(ObjectKind::Blob, b"same");
    let tree = object_id(ObjectKind::Tree, b"same");
    let changeset = object_id(ObjectKind::Changeset, b"same");
    assert_ne!(blob, tree);
    assert_ne!(tree, changeset);
    assert_ne!(blob, changeset);
}
