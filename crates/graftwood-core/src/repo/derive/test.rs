//! Checks how changes become new trees, and which changes are refused.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use graftwood_proto::{Change, EntryKind, ObjectId, ObjectKind, RepoPath, TreeEntry};

use super::{Derived, derive_root_tree};
use crate::store::{MemoryObjectStore, NewObject, ObjectStore};
use crate::{Error, decode_tree, encode_tree, object_id};

fn path(text: &str) -> RepoPath {
    RepoPath::new(text).unwrap()
}

fn blob(text: &str) -> ObjectId {
    object_id(ObjectKind::Blob, text.as_bytes())
}

fn put(text: &str, kind: EntryKind) -> Change {
    put_at(text, kind, text)
}

fn put_at(at: &str, kind: EntryKind, body: &str) -> Change {
    Change::Upsert {
        path: path(at),
        kind,
        blob: blob(body),
    }
}

fn del(at: &str) -> Change {
    Change::Delete { path: path(at) }
}

/// Stores the trees a derivation produced, so the next one can build on it.
fn keep(store: &MemoryObjectStore, derived: &Derived) {
    for (id, payload) in &derived.trees {
        store
            .put_all(&[NewObject::new(*id, ObjectKind::Tree, payload)])
            .unwrap();
    }
}

fn build(store: &MemoryObjectStore, base: Option<ObjectId>, changes: &[Change]) -> Derived {
    let derived = derive_root_tree(store, base, changes).unwrap();
    keep(store, &derived);
    derived
}

fn rule(error: Error) -> (String, &'static str) {
    match error {
        Error::InvalidChange { path, rule } => (path, rule),
        other => panic!("not an invalid change: {other:?}"),
    }
}

fn failure(
    base: Option<ObjectId>,
    store: &MemoryObjectStore,
    changes: &[Change],
) -> (String, &'static str) {
    rule(derive_root_tree(store, base, changes).unwrap_err())
}

#[test]
fn trees_are_listed_children_first_and_siblings_by_name() {
    let store = MemoryObjectStore::new();
    let derived = build(
        &store,
        None,
        &[
            put("b/y", EntryKind::File),
            put("a/x", EntryKind::File),
            put("a/deep/z", EntryKind::File),
        ],
    );
    let ids: Vec<ObjectId> = derived.trees.iter().map(|(id, _)| *id).collect();
    assert_eq!(ids.len(), 4);
    assert_eq!(*ids.last().unwrap(), derived.root);
    let payload = |index: usize| decode_tree(&derived.trees[index].1).unwrap();
    // a/deep, then a, then b, then the root.
    assert_eq!(payload(0)[0].name, "z");
    assert_eq!(
        payload(1)
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        ["deep", "x"]
    );
    assert_eq!(payload(2)[0].name, "y");
    assert_eq!(
        payload(3)
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
    for (id, bytes) in &derived.trees {
        assert_eq!(*id, object_id(ObjectKind::Tree, bytes));
    }
}

#[test]
fn directories_off_the_changed_paths_are_never_read() {
    let store = MemoryObjectStore::new();
    let phantom = ObjectId::from_bytes([0xee; 32]);
    let base_entries = [
        TreeEntry::new("far", EntryKind::Tree, phantom),
        TreeEntry::new("near", EntryKind::File, blob("n")),
    ];
    let payload = encode_tree(&base_entries);
    let base = object_id(ObjectKind::Tree, &payload);
    store
        .put_all(&[NewObject::new(base, ObjectKind::Tree, &payload)])
        .unwrap();
    let derived = derive_root_tree(&store, Some(base), &[put("top", EntryKind::File)]).unwrap();
    assert_eq!(derived.trees.len(), 1);
    let root = decode_tree(&derived.trees[0].1).unwrap();
    assert_eq!(root[0].id, phantom);
    assert_eq!(root.len(), 3);
}

#[test]
fn a_missing_or_garbled_base_tree_propagates_its_error() {
    let store = MemoryObjectStore::new();
    let missing = ObjectId::from_bytes([1; 32]);
    assert_eq!(
        derive_root_tree(&store, Some(missing), &[]).unwrap_err(),
        Error::NotFound(missing)
    );
    let junk = b"zzz";
    let junk_id = object_id(ObjectKind::Tree, junk);
    store
        .put_all(&[NewObject::new(junk_id, ObjectKind::Tree, junk)])
        .unwrap();
    assert!(matches!(
        derive_root_tree(&store, Some(junk_id), &[]).unwrap_err(),
        Error::Malformed { what: "tree", .. }
    ));
}

#[test]
fn removing_every_file_leaves_the_empty_tree_alone_in_the_list() {
    let store = MemoryObjectStore::new();
    let first = build(&store, None, &[put("a/b/c", EntryKind::File)]);
    let second = build(&store, Some(first.root), &[del("a/b/c")]);
    assert_eq!(second.root, object_id(ObjectKind::Tree, b""));
    assert_eq!(second.trees, vec![(second.root, Vec::new())]);
}

#[test]
fn no_changes_to_nothing_is_the_empty_tree() {
    let store = MemoryObjectStore::new();
    let derived = derive_root_tree(&store, None, &[]).unwrap();
    assert_eq!(derived.root, object_id(ObjectKind::Tree, b""));
    assert_eq!(derived.trees.len(), 1);
}

#[test]
fn emptied_directories_are_dropped_up_the_chain_but_siblings_stay() {
    let store = MemoryObjectStore::new();
    let first = build(
        &store,
        None,
        &[
            put("a/b/c", EntryKind::File),
            put("a/keep", EntryKind::File),
        ],
    );
    let second = build(&store, Some(first.root), &[del("a/b/c")]);
    let top = decode_tree(&second.trees.last().unwrap().1).unwrap();
    assert_eq!(top.len(), 1);
    let a = decode_tree(&store.get(top[0].id).unwrap()).unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].name, "keep");
}

#[test]
fn deletes_run_before_upserts_so_files_and_directories_can_swap() {
    let store = MemoryObjectStore::new();
    let first = build(
        &store,
        None,
        &[put("f", EntryKind::File), put("d/inner", EntryKind::File)],
    );
    let second = build(
        &store,
        Some(first.root),
        &[
            put("d", EntryKind::Executable),
            put("f/inner", EntryKind::File),
            del("d/inner"),
            del("f"),
        ],
    );
    let top = decode_tree(&second.trees.last().unwrap().1).unwrap();
    assert_eq!(
        (top[0].name.as_str(), top[0].kind),
        ("d", EntryKind::Executable)
    );
    assert_eq!((top[1].name.as_str(), top[1].kind), ("f", EntryKind::Tree));
}

#[test]
fn an_upsert_replaces_a_different_blob_or_kind() {
    let store = MemoryObjectStore::new();
    let first = build(&store, None, &[put("f", EntryKind::File)]);
    let new_body = build(
        &store,
        Some(first.root),
        &[put_at("f", EntryKind::File, "other")],
    );
    let new_kind = build(&store, Some(first.root), &[put("f", EntryKind::Symlink)]);
    assert_ne!(new_body.root, first.root);
    assert_ne!(new_kind.root, first.root);
    assert_ne!(new_kind.root, new_body.root);
}

#[test]
fn a_delete_of_a_directory_is_refused() {
    let store = MemoryObjectStore::new();
    let first = build(&store, None, &[put("d/f", EntryKind::File)]);
    assert_eq!(
        failure(Some(first.root), &store, &[del("d")]),
        ("d".to_owned(), "deletes a directory")
    );
}

#[test]
fn a_delete_of_something_absent_or_under_a_file_is_refused() {
    let store = MemoryObjectStore::new();
    let first = build(
        &store,
        None,
        &[put("d/f", EntryKind::File), put("g", EntryKind::File)],
    );
    for target in ["nope", "nope/deeper", "g/under", "d/other"] {
        assert_eq!(
            failure(Some(first.root), &store, &[del(target)]),
            (target.to_owned(), "deletes a missing file")
        );
    }
    assert_eq!(
        failure(None, &store, &[del("x")]),
        ("x".to_owned(), "deletes a missing file")
    );
}

#[test]
fn an_upsert_that_changes_nothing_is_refused() {
    let store = MemoryObjectStore::new();
    let first = build(&store, None, &[put("d/f", EntryKind::File)]);
    assert_eq!(
        failure(Some(first.root), &store, &[put("d/f", EntryKind::File)]),
        ("d/f".to_owned(), "upsert does not change the file")
    );
}

#[test]
fn an_upsert_onto_a_directory_is_refused() {
    let store = MemoryObjectStore::new();
    let first = build(&store, None, &[put("d/f", EntryKind::File)]);
    assert_eq!(
        failure(
            Some(first.root),
            &store,
            &[put_at("d", EntryKind::File, "x")]
        ),
        ("d".to_owned(), "path is a directory")
    );
    // A directory created earlier in the same set of changes counts too.
    assert_eq!(
        failure(
            None,
            &store,
            &[
                put("n/f", EntryKind::File),
                put_at("n", EntryKind::File, "y")
            ]
        ),
        ("n".to_owned(), "path is a directory")
    );
}

#[test]
fn an_upsert_beneath_a_file_is_refused() {
    let store = MemoryObjectStore::new();
    let first = build(&store, None, &[put("f", EntryKind::File)]);
    assert_eq!(
        failure(Some(first.root), &store, &[put("f/g/h", EntryKind::File)]),
        ("f/g/h".to_owned(), "a parent is a file")
    );
}

#[test]
fn a_failure_while_reading_a_subdirectory_propagates() {
    let store = MemoryObjectStore::new();
    let phantom = ObjectId::from_bytes([0xdd; 32]);
    let payload = encode_tree(&[TreeEntry::new("sub", EntryKind::Tree, phantom)]);
    let base = object_id(ObjectKind::Tree, &payload);
    store
        .put_all(&[NewObject::new(base, ObjectKind::Tree, &payload)])
        .unwrap();
    assert_eq!(
        derive_root_tree(&store, Some(base), &[put("sub/x", EntryKind::File)]).unwrap_err(),
        Error::NotFound(phantom)
    );
    assert_eq!(
        derive_root_tree(&store, Some(base), &[del("sub/x")]).unwrap_err(),
        Error::NotFound(phantom)
    );
}
