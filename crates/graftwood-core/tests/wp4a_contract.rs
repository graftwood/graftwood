//! The engine's kernel as a consumer sees it: hashing, clocks, the tree and frame encodings, the error type,
//! and root-tree derivation (through `Repository`). Written from `docs/relicensing/specs/WP4a-core-kernel.md`;
//! nothing here reaches into a module's internals.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::len_zero,
    clippy::assert_is_empty,
    clippy::default_constructed_unit_structs
)]

// Every name the crate root must export.
#[allow(unused_imports)]
use graftwood_core::{
    BlameResponse, BlameRun, ChainCreated, ChainItem, Change, ChangesRequest, ChangesResponse,
    Changeset, ChangesetInfo, ChangesetRecord, ChangesetSummary, Clock, CreateChain,
    CreateChangeset, DaemonInfo, DiffPage, DiffRequest, EntryKind, Error, ErrorBody, FetchObjects,
    FixedClock, FrameWriter, IsAncestorRequest, IsAncestorResponse, LandRequest, LandResponse,
    ListRefs, ListTreeRequest, ListedEntry, LogPage, LogRecord, LogRequest, MAX_CHAIN, MAX_CHANGES,
    MAX_FETCH_BYTES, MAX_FETCH_OBJECTS, MAX_TEXT, MemoryMetadataStore, MemoryObjectStore,
    MergeBaseRequest, MergeBaseResponse, MetadataStore, NewObject, ObjectId, ObjectKind,
    ObjectStore, PROTOCOL_VERSION, ParseIdError, PathError, PrincipalInfo, ReadFileRequest,
    RebasePlan, RebaseRequest, RebaseResponse, RefPage, RefValue, Replayed, RepoPath, Repository,
    Rescan, Result, RevertRequest, ServerInfo, StatEntry, StatRequest, StoredObjects, SystemClock,
    Token, TreeEntry, TreePage, UpdateRef, WatchRequest, WatchResponse, WhoAmI, check_batch,
    decode_changeset, decode_frames, decode_tree, encode_changeset, encode_tree, is_compatible,
    land, object_id,
};

fn id(fill: u8) -> ObjectId {
    ObjectId::from_bytes([fill; 32])
}

// ---- hashing -------------------------------------------------------------------------------

fn expected_id(kind: &str, payload: &[u8]) -> ObjectId {
    let mut bytes = Vec::new();
    bytes.extend_from_slice(kind.as_bytes());
    bytes.push(b' ');
    bytes.extend_from_slice(payload.len().to_string().as_bytes());
    bytes.push(0);
    bytes.extend_from_slice(payload);
    ObjectId::from_bytes(*blake3::hash(&bytes).as_bytes())
}

#[test]
fn an_id_is_the_blake3_of_the_kind_the_decimal_length_and_the_payload() {
    for payload in [&b""[..], b"hello\n", &[0_u8; 300], b"a\0b"] {
        assert_eq!(
            object_id(ObjectKind::Blob, payload),
            expected_id("blob", payload)
        );
        assert_eq!(
            object_id(ObjectKind::Tree, payload),
            expected_id("tree", payload)
        );
        assert_eq!(
            object_id(ObjectKind::Changeset, payload),
            expected_id("changeset", payload)
        );
    }
}

#[test]
fn the_kind_and_the_length_are_part_of_the_identity() {
    let same_bytes = b"identical";
    assert_ne!(
        object_id(ObjectKind::Blob, same_bytes),
        object_id(ObjectKind::Tree, same_bytes)
    );
    assert_ne!(
        object_id(ObjectKind::Blob, b"ab"),
        object_id(ObjectKind::Blob, b"abc")
    );
    assert_eq!(
        object_id(ObjectKind::Blob, b"x"),
        object_id(ObjectKind::Blob, b"x")
    );
}

// ---- clocks --------------------------------------------------------------------------------

#[test]
fn a_fixed_clock_always_reads_its_value_and_compares_by_it() {
    let clock = FixedClock(1_234);
    assert_eq!((clock.now_millis(), clock.now_millis()), (1_234, 1_234));
    assert_eq!(clock, FixedClock(1_234));
    assert_ne!(clock, FixedClock(5));
    let copy = clock;
    assert_eq!(copy.0, 1_234);
    assert!(format!("{clock:?}").contains("1234"));
}

#[test]
fn the_system_clock_reads_a_plausible_time_that_does_not_go_backwards() {
    let clock = SystemClock;
    let first = clock.now_millis();
    let second = SystemClock::default().now_millis();
    // After 2020-09-13 and before the year 2100, in milliseconds.
    assert!(
        first > 1_600_000_000_000 && first < 4_102_444_800_000,
        "{first}"
    );
    assert!(second >= first);
    let boxed: Box<dyn Clock> = Box::new(clock);
    assert!(boxed.now_millis() >= first);
}

// ---- tree encoding -------------------------------------------------------------------------

fn entry(name: &str, kind: EntryKind, fill: u8) -> TreeEntry {
    TreeEntry::new(name, kind, id(fill))
}

fn malformed(error: Error) -> (&'static str, &'static str) {
    match error {
        Error::Malformed { what, reason } => (what, reason),
        other => panic!("expected a malformed error, got {other:?}"),
    }
}

#[test]
fn a_tree_is_kind_byte_name_nul_and_id_for_each_entry_in_order() {
    let entries = vec![
        entry("a", EntryKind::File, 1),
        entry("b", EntryKind::Executable, 2),
        entry("c", EntryKind::Symlink, 3),
        entry("d", EntryKind::Tree, 4),
    ];
    let bytes = encode_tree(&entries);
    let mut expected = Vec::new();
    for (letter, name, fill) in [
        (b'f', "a", 1_u8),
        (b'x', "b", 2),
        (b'l', "c", 3),
        (b'd', "d", 4),
    ] {
        expected.push(letter);
        expected.extend_from_slice(name.as_bytes());
        expected.push(0);
        expected.extend_from_slice(&[fill; 32]);
    }
    assert_eq!(bytes, expected);
    assert_eq!(decode_tree(&bytes).unwrap(), entries);
    assert!(encode_tree(&[]).is_empty());
    assert!(decode_tree(&[]).unwrap().is_empty());
}

#[test]
fn encoding_does_not_reorder_what_it_is_given() {
    let unsorted = vec![
        entry("z", EntryKind::File, 1),
        entry("a", EntryKind::File, 2),
    ];
    let bytes = encode_tree(&unsorted);
    assert_eq!(bytes[1], b'z');
    assert_eq!(
        malformed(decode_tree(&bytes).unwrap_err()),
        ("tree", "entries out of order")
    );
}

fn raw(kind: u8, name: &[u8], tail: &[u8]) -> Vec<u8> {
    let mut bytes = vec![kind];
    bytes.extend_from_slice(name);
    bytes.push(0);
    bytes.extend_from_slice(tail);
    bytes
}

#[test]
fn each_way_a_tree_can_be_malformed_has_its_reason_and_the_checks_run_in_order() {
    let reason = |bytes: &[u8]| malformed(decode_tree(bytes).unwrap_err());
    assert_eq!(
        reason(&raw(b'q', b"a", &[0; 32])),
        ("tree", "unknown entry kind")
    );
    assert_eq!(reason(b"fabc"), ("tree", "unterminated name"));
    assert_eq!(
        reason(&raw(b'f', &[0xff, 0xfe], &[0; 32])),
        ("tree", "name is not UTF-8")
    );
    assert_eq!(
        reason(&raw(b'f', b"a/b", &[0; 32])),
        ("tree", "invalid entry name")
    );
    assert_eq!(
        reason(&raw(b'f', b"", &[0; 32])),
        ("tree", "invalid entry name")
    );
    assert_eq!(
        reason(&raw(b'f', b"..", &[0; 32])),
        ("tree", "invalid entry name")
    );
    assert_eq!(
        reason(&raw(b'f', &[b'x'; 256], &[0; 32])),
        ("tree", "invalid entry name")
    );
    assert_eq!(reason(&raw(b'f', b"a", &[0; 31])), ("tree", "truncated id"));
    assert_eq!(reason(&raw(b'f', b"a", &[])), ("tree", "truncated id"));
    // Kind is judged before the name, the name before the order, the order before the id.
    assert_eq!(reason(b"q"), ("tree", "unknown entry kind"));
    let mut twice = raw(b'f', b"m", &[1; 32]);
    twice.extend(raw(b'f', b"m", &[]));
    assert_eq!(reason(&twice), ("tree", "entries out of order"));
    let mut descending = raw(b'f', b"m", &[1; 32]);
    descending.extend(raw(b'f', b"a", &[2; 31]));
    assert_eq!(reason(&descending), ("tree", "entries out of order"));
}

#[test]
fn names_may_be_any_valid_component_including_dotfiles_and_unicode() {
    let entries = vec![
        entry(".git", EntryKind::Tree, 1),
        entry("a.b", EntryKind::File, 2),
        entry("é", EntryKind::File, 3),
    ];
    assert_eq!(decode_tree(&encode_tree(&entries)).unwrap(), entries);
}

// ---- frames --------------------------------------------------------------------------------

#[test]
fn a_frame_is_an_id_a_big_endian_length_and_the_bytes() {
    let mut writer = FrameWriter::new();
    assert!(writer.is_empty() && writer.len() == 0);
    writer.push(id(1), b"hello");
    assert_eq!(writer.len(), 32 + 8 + 5);
    writer.push(id(2), b"");
    assert!(!writer.is_empty());
    assert_eq!(writer.len(), 45 + 32 + 8);
    let bytes = writer.finish();
    let mut expected = vec![1_u8; 32];
    expected.extend_from_slice(&5_u64.to_be_bytes());
    expected.extend_from_slice(b"hello");
    expected.extend_from_slice(&[2_u8; 32]);
    expected.extend_from_slice(&0_u64.to_be_bytes());
    assert_eq!(bytes, expected);
    assert_eq!(
        decode_frames(&bytes).unwrap(),
        vec![(id(1), &b"hello"[..]), (id(2), &b""[..])]
    );
    assert!(decode_frames(&[]).unwrap().is_empty());
    assert!(format!("{:?}", FrameWriter::default()).contains("FrameWriter"));
}

#[test]
fn a_cut_stream_says_where_it_was_cut() {
    let reason = |bytes: &[u8]| malformed(decode_frames(bytes).unwrap_err());
    assert_eq!(reason(&[1; 31]), ("frame", "truncated id"));
    assert_eq!(reason(&[1; 32]), ("frame", "truncated length"));
    let mut short_length = vec![1_u8; 32];
    short_length.extend_from_slice(&[0; 7]);
    assert_eq!(reason(&short_length), ("frame", "truncated length"));
    let mut cut_body = vec![1_u8; 32];
    cut_body.extend_from_slice(&10_u64.to_be_bytes());
    cut_body.extend_from_slice(b"short");
    assert_eq!(reason(&cut_body), ("frame", "truncated body"));
    // A good frame followed by a cut one is an error, not a partial answer.
    let mut good_then_bad = FrameWriter::new();
    good_then_bad.push(id(3), b"ok");
    let mut bytes = good_then_bad.finish();
    bytes.extend_from_slice(&[9; 5]);
    assert_eq!(reason(&bytes), ("frame", "truncated id"));
}

#[test]
fn a_length_too_large_for_the_machine_or_the_data_is_an_error_not_a_panic() {
    let mut bytes = vec![1_u8; 32];
    bytes.extend_from_slice(&u64::MAX.to_be_bytes());
    let (what, reason) = malformed(decode_frames(&bytes).unwrap_err());
    assert_eq!(what, "frame");
    assert!(
        reason == "truncated body" || reason == "length out of range",
        "{reason}"
    );
}

#[test]
fn decoded_frames_borrow_the_input_and_ids_are_not_checked() {
    let mut writer = FrameWriter::new();
    writer.push(id(9), b"not the hash of these bytes");
    let bytes = writer.finish();
    let frames = decode_frames(&bytes).unwrap();
    assert_eq!(frames[0].0, id(9));
    assert!(std::ptr::eq(frames[0].1.as_ptr(), bytes[40..].as_ptr()));
}

// ---- errors --------------------------------------------------------------------------------

#[test]
fn every_error_says_what_it_says_and_has_its_wire_code() {
    let path = RepoPath::new("a/b").unwrap();
    let cases: Vec<(Error, String, &str)> = vec![
        (
            Error::InvalidPath(RepoPath::new("a//b").unwrap_err()),
            "invalid path \"a//b\": empty component".to_owned(),
            "InvalidPath",
        ),
        (
            Error::InvalidChange {
                path: "p".into(),
                rule: "r",
            },
            "invalid change at \"p\": r".to_owned(),
            "InvalidChange",
        ),
        (
            Error::NotFound(id(1)),
            format!("object {} not found", id(1)),
            "NotFound",
        ),
        (
            Error::NoSuchRef("main".into()),
            "ref \"main\" not found".to_owned(),
            "NotFound",
        ),
        (
            Error::RefConflict {
                name: "main".into(),
                current: Some(id(2)),
            },
            format!("ref \"main\" conflict: it points at {}", id(2)),
            "RefConflict",
        ),
        (
            Error::RefConflict {
                name: "main".into(),
                current: None,
            },
            "ref \"main\" conflict: it points at nothing".to_owned(),
            "RefConflict",
        ),
        (
            Error::CorruptObject {
                expected: id(1),
                actual: id(2),
            },
            format!("object {} hashes to {}", id(1), id(2)),
            "CorruptObject",
        ),
        (
            Error::Malformed {
                what: "tree",
                reason: "bad",
            },
            "malformed tree: bad".to_owned(),
            "Malformed",
        ),
        (
            Error::NoSuchPath {
                changeset: id(3),
                path: path.clone(),
            },
            format!("path \"a/b\" not found in changeset {}", id(3)),
            "NotFound",
        ),
        (
            Error::LimitExceeded { limit: 7 },
            "limit exceeded: at most 7".to_owned(),
            "LimitExceeded",
        ),
        (
            Error::InvalidArgument {
                reason: "why".into(),
            },
            "invalid argument: why".to_owned(),
            "InvalidArgument",
        ),
        (
            Error::NotOnFirstParentLine { until: id(4) },
            format!("{} is not on the first-parent line being walked", id(4)),
            "NotOnFirstParentLine",
        ),
        (
            Error::Storage {
                operation: "append",
                message: "disk full".into(),
            },
            "storage failed during append: disk full".to_owned(),
            "StorageError",
        ),
        (
            Error::CorruptStore {
                reason: "gap".into(),
            },
            "corrupt store: gap".to_owned(),
            "CorruptStore",
        ),
        (
            Error::MergeConflict {
                paths: vec![path.clone()],
            },
            "1 path conflicts: a/b".to_owned(),
            "MergeConflict",
        ),
        (
            Error::MergeConflict {
                paths: vec![path.clone(), RepoPath::new("c").unwrap()],
            },
            "2 paths conflict: a/b, c".to_owned(),
            "MergeConflict",
        ),
    ];
    for (error, message, code) in cases {
        assert_eq!(error.to_string(), message);
        assert_eq!(error.code(), code, "{error}");
    }
}

#[test]
fn a_failure_in_a_chain_carries_the_code_of_the_failure_and_says_which_item() {
    let inner = Error::LimitExceeded { limit: 3 };
    let chained = Error::InChain {
        index: 4,
        source: Box::new(Error::LimitExceeded { limit: 3 }),
    };
    assert_eq!(
        chained.to_string(),
        "changeset 4 of the chain: limit exceeded: at most 3"
    );
    assert_eq!(chained.code(), "LimitExceeded");
    let nested = Error::InChain {
        index: 0,
        source: Box::new(chained),
    };
    assert_eq!(nested.code(), "LimitExceeded");
    assert_ne!(nested, inner);
    assert_eq!(
        Error::LimitExceeded { limit: 3 },
        inner,
        "errors compare by value"
    );
}

#[test]
fn a_path_error_converts_into_an_invalid_path_error() {
    let converted: Error = RepoPath::new("").unwrap_err().into();
    assert!(matches!(converted, Error::InvalidPath(_)));
    let as_std: &dyn std::error::Error = &Error::NoSuchRef("x".into());
    assert!(as_std.source().is_none());
}

// ---- root-tree derivation, through the repository ------------------------------------------

fn path(text: &str) -> RepoPath {
    RepoPath::new(text).unwrap()
}

fn upsert(repo: &mut Repository, at: &str, body: &str) -> Change {
    Change::Upsert {
        path: path(at),
        kind: EntryKind::File,
        blob: repo.put_blob(body.as_bytes()).unwrap(),
    }
}

fn delete(at: &str) -> Change {
    Change::Delete { path: path(at) }
}

fn commit(
    repo: &mut Repository,
    parents: &[ObjectId],
    changes: Vec<Change>,
    message: &str,
) -> Result<ChangesetInfo> {
    repo.create_changeset(CreateChangeset::new(
        parents.to_vec(),
        changes,
        "t",
        message,
    ))
}

fn rule_of(error: Error) -> (String, &'static str) {
    match error {
        Error::InvalidChange { path, rule } => (path, rule),
        other => panic!("expected an invalid change, got {other:?}"),
    }
}

fn blob_id(body: &str) -> ObjectId {
    object_id(ObjectKind::Blob, body.as_bytes())
}

fn tree_id(entries: &[TreeEntry]) -> ObjectId {
    object_id(ObjectKind::Tree, &encode_tree(entries))
}

#[test]
fn a_root_tree_is_built_bottom_up_from_the_changed_paths() {
    let mut repo = Repository::new();
    let changes = vec![
        upsert(&mut repo, "src/lib/a.rs", "a"),
        upsert(&mut repo, "src/main.rs", "m"),
        upsert(&mut repo, "README.md", "r"),
    ];
    let info = commit(&mut repo, &[], changes, "root").unwrap();
    let lib = tree_id(&[TreeEntry::new("a.rs", EntryKind::File, blob_id("a"))]);
    let src = tree_id(&[
        TreeEntry::new("lib", EntryKind::Tree, lib),
        TreeEntry::new("main.rs", EntryKind::File, blob_id("m")),
    ]);
    let root = tree_id(&[
        TreeEntry::new("README.md", EntryKind::File, blob_id("r")),
        TreeEntry::new("src", EntryKind::Tree, src),
    ]);
    assert_eq!(info.root_tree, root);
    assert_eq!(repo.tree(src).unwrap().len(), 2);
}

#[test]
fn a_change_deep_in_a_tree_leaves_every_other_directory_with_its_id() {
    let mut repo = Repository::new();
    let first = vec![
        upsert(&mut repo, "a/x", "1"),
        upsert(&mut repo, "b/y", "2"),
        upsert(&mut repo, "c/z", "3"),
    ];
    let base = commit(&mut repo, &[], first, "base").unwrap();
    let edit = upsert(&mut repo, "b/y", "2 edited");
    let next = commit(&mut repo, &[base.id], vec![edit], "edit").unwrap();
    let before = repo.tree(base.root_tree).unwrap();
    let after = repo.tree(next.root_tree).unwrap();
    assert_eq!(before.len(), 3);
    assert_eq!(
        (before[0].id, before[2].id),
        (after[0].id, after[2].id),
        "untouched directories keep their ids"
    );
    assert_ne!(before[1].id, after[1].id);
    assert_ne!(base.root_tree, next.root_tree);
}

#[test]
fn deleting_the_last_file_removes_its_directories_and_an_empty_result_is_the_empty_tree() {
    let mut repo = Repository::new();
    let add = vec![
        upsert(&mut repo, "d/e/f", "x"),
        upsert(&mut repo, "keep", "k"),
    ];
    let base = commit(&mut repo, &[], add, "base").unwrap();
    let next = commit(&mut repo, &[base.id], vec![delete("d/e/f")], "drop").unwrap();
    let names: Vec<String> = repo
        .tree(next.root_tree)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["keep"], "d and d/e are gone");
    let last = commit(&mut repo, &[next.id], vec![delete("keep")], "empty").unwrap();
    assert_eq!(last.root_tree, object_id(ObjectKind::Tree, b""));
    assert!(repo.tree(last.root_tree).unwrap().is_empty());
}

#[test]
fn a_file_may_become_a_directory_and_a_directory_a_file_in_one_changeset() {
    let mut repo = Repository::new();
    let add = vec![
        upsert(&mut repo, "p", "file"),
        upsert(&mut repo, "q/inner", "i"),
    ];
    let base = commit(&mut repo, &[], add, "base").unwrap();
    let swap = vec![
        delete("p"),
        upsert(&mut repo, "p/now-a-dir", "d"),
        delete("q/inner"),
        upsert(&mut repo, "q", "now-a-file"),
    ];
    let next = commit(&mut repo, &[base.id], swap, "swap").unwrap();
    let top = repo.tree(next.root_tree).unwrap();
    assert_eq!((top[0].name.as_str(), top[0].kind), ("p", EntryKind::Tree));
    assert_eq!((top[1].name.as_str(), top[1].kind), ("q", EntryKind::File));
}

#[test]
fn an_upsert_replaces_a_file_with_other_content_or_another_kind() {
    let mut repo = Repository::new();
    let first = vec![upsert(&mut repo, "f", "one")];
    let base = commit(&mut repo, &[], first, "base").unwrap();
    let blob = repo.put_blob(b"one").unwrap();
    let chmod = Change::Upsert {
        path: path("f"),
        kind: EntryKind::Executable,
        blob,
    };
    let next = commit(&mut repo, &[base.id], vec![chmod], "chmod").unwrap();
    assert_eq!(
        repo.tree(next.root_tree).unwrap()[0].kind,
        EntryKind::Executable
    );
}

#[test]
fn each_way_a_change_can_be_invalid_has_its_rule_and_its_path() {
    let mut repo = Repository::new();
    let add = vec![
        upsert(&mut repo, "dir/file", "x"),
        upsert(&mut repo, "top", "t"),
    ];
    let base = commit(&mut repo, &[], add, "base").unwrap();
    let mut rule =
        |changes: Vec<Change>| rule_of(commit(&mut repo, &[base.id], changes, "bad").unwrap_err());
    assert_eq!(
        rule(vec![delete("dir")]),
        ("dir".to_owned(), "deletes a directory")
    );
    assert_eq!(
        rule(vec![delete("nope")]),
        ("nope".to_owned(), "deletes a missing file")
    );
    assert_eq!(
        rule(vec![delete("nope/deeper")]),
        ("nope/deeper".to_owned(), "deletes a missing file")
    );
    assert_eq!(
        rule(vec![delete("top/under-a-file")]),
        ("top/under-a-file".to_owned(), "deletes a missing file")
    );
    assert_eq!(
        rule(vec![delete("dir/missing")]),
        ("dir/missing".to_owned(), "deletes a missing file")
    );
    let same = Change::Upsert {
        path: path("top"),
        kind: EntryKind::File,
        blob: blob_id("t"),
    };
    assert_eq!(
        rule(vec![same]),
        ("top".to_owned(), "upsert does not change the file")
    );
    let over_dir = Change::Upsert {
        path: path("dir"),
        kind: EntryKind::File,
        blob: blob_id("t"),
    };
    assert_eq!(
        rule(vec![over_dir]),
        ("dir".to_owned(), "path is a directory")
    );
    let under_file = Change::Upsert {
        path: path("top/child"),
        kind: EntryKind::File,
        blob: blob_id("t"),
    };
    assert_eq!(
        rule(vec![under_file]),
        ("top/child".to_owned(), "a parent is a file")
    );
}
