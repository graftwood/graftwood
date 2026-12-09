//! Tests for the cache's memory.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use graftwood_core::{NewObject, ObjectId, ObjectKind, ObjectStore, object_id};

use super::Generations;

fn blob(text: &str) -> (ObjectId, Vec<u8>) {
    (
        object_id(ObjectKind::Blob, text.as_bytes()),
        text.as_bytes().to_vec(),
    )
}

fn put(store: &Generations, text: &str) -> ObjectId {
    let (id, bytes) = blob(text);
    store
        .put_all(&[NewObject::new(id, ObjectKind::Blob, &bytes)])
        .unwrap();
    id
}

#[test]
fn what_is_put_in_is_got_back_and_known() {
    let store = Generations::new(1 << 20);
    let id = put(&store, "hello");
    assert!(store.contains(id).unwrap());
    assert_eq!(&*store.get(id).unwrap(), b"hello");
    assert!(!store.contains(blob("other").0).unwrap());
    assert!(store.get(blob("other").0).is_err());
    assert!(store.bytes() >= 5);
    assert!(format!("{store:?}").contains("max_bytes"));
}

#[test]
fn an_object_that_does_not_hash_to_its_id_is_never_stored() {
    let store = Generations::new(1 << 20);
    let forged = NewObject::new(blob("real").0, ObjectKind::Blob, b"forged");
    assert!(store.put_all(&[forged]).is_err());
    assert!(!store.contains(blob("real").0).unwrap());
}

#[test]
fn the_oldest_generation_is_dropped_once_the_young_one_passes_half_the_bound() {
    // A bound of 20 bytes rotates when the young generation passes 10.
    let store = Generations::new(20);
    let first = put(&store, "0123456789ab");
    assert!(store.contains(first).unwrap(), "now the old generation");
    let second = put(&store, "ABCDEFGHIJKL");
    assert!(store.contains(second).unwrap());
    assert!(
        !store.contains(first).unwrap(),
        "two rotations on, the first is gone"
    );
}

#[test]
fn a_hit_in_the_old_generation_keeps_the_object_for_longer() {
    let store = Generations::new(20);
    let first = put(&store, "0123456789ab");
    // `first` is now in the old generation; using it copies it into the young one.
    assert_eq!(&*store.get(first).unwrap(), b"0123456789ab");
    put(&store, "x");
    assert!(store.contains(first).unwrap());
}
