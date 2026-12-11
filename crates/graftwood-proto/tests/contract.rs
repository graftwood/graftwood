//! The protocol vocabulary as a consumer sees it: identifiers, paths, entries, changesets, refs, and
//! error bodies, through the public interface and their JSON forms. Written from
//! `docs/relicensing/specs/WP3-proto.md`; nothing here reaches into a module's internals.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use graftwood_proto::{
    ChainCreated, ChainItem, Change, Changeset, ChangesetInfo, ChangesetRecord, CreateChain,
    CreateChangeset, EntryKind, ErrorBody, FetchObjects, ListRefs, ObjectId, ObjectKind,
    PROTOCOL_VERSION, ParseIdError, PathError, RefPage, RefValue, RepoPath, ServerInfo,
    StoredObjects, TreeEntry, UpdateRef, is_compatible,
};
use serde_json::{Value, json};

fn id(fill: u8) -> ObjectId {
    ObjectId::from_bytes([fill; 32])
}

fn path(text: &str) -> RepoPath {
    RepoPath::new(text).unwrap()
}

fn round_trip<T>(value: &T) -> Value
where
    T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let encoded = serde_json::to_value(value).unwrap();
    let decoded: T = serde_json::from_value(encoded.clone()).unwrap();
    assert_eq!(&decoded, value, "a value must survive its own JSON form");
    encoded
}

// ---- object ids ----------------------------------------------------------------------------

#[test]
fn an_id_prints_as_sixty_four_lowercase_hex_digits_and_parses_back() {
    let mut bytes = [0_u8; 32];
    bytes[0] = 0xab;
    bytes[1] = 0x01;
    bytes[31] = 0xff;
    let made = ObjectId::from_bytes(bytes);
    let text = made.to_string();
    assert_eq!(text.len(), 64);
    assert!(text.starts_with("ab01"));
    assert!(text.ends_with("ff"));
    assert!(
        text.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    );
    let parsed: ObjectId = text.parse().unwrap();
    assert_eq!(parsed, made);
    assert_eq!(parsed.as_bytes(), &bytes);
    assert_eq!(ObjectId::LEN, 32);
}

#[test]
fn an_id_debug_form_wraps_its_text() {
    assert_eq!(
        format!("{:?}", id(0x0f)),
        format!("ObjectId({})", "0f".repeat(32))
    );
}

#[test]
fn ids_order_and_hash_by_their_bytes() {
    assert!(id(1) < id(2));
    let mut set = std::collections::HashSet::new();
    assert!(set.insert(id(7)));
    assert!(!set.insert(id(7)));
}

#[test]
fn a_string_of_the_wrong_length_names_its_length_before_any_digit_is_judged() {
    assert_eq!("".parse::<ObjectId>().unwrap_err(), ParseIdError::Length(0));
    assert_eq!(
        "ab".parse::<ObjectId>().unwrap_err(),
        ParseIdError::Length(2)
    );
    assert_eq!(
        "zz".repeat(32).parse::<ObjectId>().unwrap_err(),
        ParseIdError::Digit('z')
    );
    let long = "a".repeat(65);
    assert_eq!(
        long.parse::<ObjectId>().unwrap_err(),
        ParseIdError::Length(65)
    );
    // The length is in bytes: a two-byte character in a 63-character string makes 64 bytes, and is a digit error.
    let wide = format!("{}é", "a".repeat(62));
    assert_eq!(wide.len(), 64);
    assert!(matches!(
        wide.parse::<ObjectId>(),
        Err(ParseIdError::Digit(_))
    ));
}

#[test]
fn the_first_bad_digit_is_the_one_reported_and_uppercase_is_refused() {
    let mut text = "a".repeat(64);
    text.replace_range(10..11, "G");
    text.replace_range(20..21, "x");
    assert_eq!(
        text.parse::<ObjectId>().unwrap_err(),
        ParseIdError::Digit('G')
    );
    assert_eq!(
        "A".repeat(64).parse::<ObjectId>().unwrap_err(),
        ParseIdError::Digit('A')
    );
}

#[test]
fn parse_errors_say_what_was_wrong() {
    assert_eq!(
        ParseIdError::Length(3).to_string(),
        "object id must be 64 characters, got 3"
    );
    assert_eq!(
        ParseIdError::Digit('Q').to_string(),
        "object id holds 'Q', not a lowercase hex digit"
    );
    let as_error: &dyn std::error::Error = &ParseIdError::Length(1);
    assert!(as_error.source().is_none());
}

#[test]
fn an_id_is_a_json_string_and_a_bad_string_is_a_decode_error_with_the_parse_message() {
    let text = "0a".repeat(32);
    assert_eq!(round_trip(&id(0x0a)), json!(text));
    let error = serde_json::from_value::<ObjectId>(json!("short")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("object id must be 64 characters, got 5"),
        "{error}"
    );
    assert!(serde_json::from_value::<ObjectId>(json!(12)).is_err());
}

#[test]
fn object_kinds_have_names_and_snake_case_json() {
    for (kind, name) in [
        (ObjectKind::Blob, "blob"),
        (ObjectKind::Tree, "tree"),
        (ObjectKind::Changeset, "changeset"),
    ] {
        assert_eq!(kind.name(), name);
        assert_eq!(round_trip(&kind), json!(name));
    }
}

// ---- paths ---------------------------------------------------------------------------------

#[test]
fn a_path_keeps_its_text_and_splits_into_components() {
    let p = path("src/proto/lib.rs");
    assert_eq!(p.as_str(), "src/proto/lib.rs");
    assert_eq!(p.to_string(), "src/proto/lib.rs");
    assert_eq!(
        p.components().collect::<Vec<_>>(),
        ["src", "proto", "lib.rs"]
    );
    assert_eq!(path("top").components().collect::<Vec<_>>(), ["top"]);
    assert_eq!(path(".git/config").components().next(), Some(".git"));
    assert!(RepoPath::new(String::from("owned/string")).is_ok());
    assert_eq!((RepoPath::MAX_COMPONENT, RepoPath::MAX_LEN), (255, 4096));
}

fn rule_of(text: &str) -> &'static str {
    RepoPath::new(text).unwrap_err().rule
}

#[test]
fn each_rule_has_its_text_and_the_first_broken_component_decides() {
    assert_eq!(rule_of(""), "empty component");
    assert_eq!(rule_of("/a"), "empty component");
    assert_eq!(rule_of("a/"), "empty component");
    assert_eq!(rule_of("a//b"), "empty component");
    assert_eq!(rule_of("."), "`.` or `..` component");
    assert_eq!(rule_of("a/../b"), "`.` or `..` component");
    assert_eq!(rule_of("a/b\0c"), "component contains NUL");
    assert_eq!(rule_of(&"x".repeat(256)), "component longer than 255 bytes");
    assert!(RepoPath::new("x".repeat(255)).is_ok());
    // Left to right: the empty component comes before the dot-dot, and the dot-dot before the NUL.
    assert_eq!(rule_of("a//.."), "empty component");
    assert_eq!(rule_of("../\0"), "`.` or `..` component");
    assert_eq!(rule_of("\0/.."), "component contains NUL");
}

#[test]
fn the_whole_path_length_is_checked_before_its_components() {
    let at_the_limit = format!("{}/{}", "a".repeat(255), "b".repeat(255));
    assert!(RepoPath::new(at_the_limit).is_ok());
    let components_of_255 = vec!["c".repeat(255); 17].join("/");
    assert!(components_of_255.len() > RepoPath::MAX_LEN);
    assert_eq!(rule_of(&components_of_255), "path longer than 4096 bytes");
    // Too long overall and also empty-component: the length wins.
    assert_eq!(
        rule_of(&format!("{}//", "d/".repeat(2100))),
        "path longer than 4096 bytes"
    );
    let exactly = "e/".repeat(2047) + "ee";
    assert_eq!(exactly.len(), RepoPath::MAX_LEN - 2 + 2);
    assert!(RepoPath::new(exactly).is_ok());
}

#[test]
fn a_path_error_names_the_text_and_the_rule() {
    let error: PathError = RepoPath::new("a/../b").unwrap_err();
    assert_eq!(error.path, "a/../b");
    assert_eq!(
        error.to_string(),
        "invalid path \"a/../b\": `.` or `..` component"
    );
    let as_error: &dyn std::error::Error = &error;
    assert!(as_error.source().is_none());
}

#[test]
fn paths_order_as_text_and_travel_as_json_strings() {
    assert!(path("a/b") < path("a/c"));
    assert!(path("a") < path("a/b"));
    assert_eq!(round_trip(&path("x/y")), json!("x/y"));
    let error = serde_json::from_value::<RepoPath>(json!("a//b")).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("invalid path \"a//b\": empty component"),
        "{error}"
    );
    assert!(serde_json::from_value::<RepoPath>(json!(1)).is_err());
}

// ---- entries -------------------------------------------------------------------------------

#[test]
fn entry_kinds_are_snake_case_words() {
    for (kind, word) in [
        (EntryKind::File, "file"),
        (EntryKind::Executable, "executable"),
        (EntryKind::Symlink, "symlink"),
        (EntryKind::Tree, "tree"),
    ] {
        assert_eq!(round_trip(&kind), json!(word));
    }
}

#[test]
fn a_tree_entry_has_a_name_a_kind_and_an_id() {
    let entry = TreeEntry::new(String::from("main.rs"), EntryKind::Executable, id(3));
    assert_eq!(
        (entry.name.as_str(), entry.kind, entry.id),
        ("main.rs", EntryKind::Executable, id(3))
    );
    assert_eq!(
        round_trip(&entry),
        json!({"name": "main.rs", "kind": "executable", "id": id(3).to_string()})
    );
}

// ---- changes and changesets ----------------------------------------------------------------

fn upsert(at: &str, fill: u8) -> Change {
    Change::Upsert {
        path: path(at),
        kind: EntryKind::File,
        blob: id(fill),
    }
}

fn delete(at: &str) -> Change {
    Change::Delete { path: path(at) }
}

#[test]
fn a_change_is_tagged_by_its_operation() {
    assert_eq!(
        round_trip(&upsert("a.txt", 1)),
        json!({"op": "upsert", "path": "a.txt", "kind": "file", "blob": id(1).to_string()})
    );
    assert_eq!(
        round_trip(&delete("a.txt")),
        json!({"op": "delete", "path": "a.txt"})
    );
    assert!(serde_json::from_value::<Change>(json!({"op": "rename", "path": "a"})).is_err());
    assert!(serde_json::from_value::<Change>(json!({"path": "a"})).is_err());
    assert_eq!(upsert("p/q", 1).path().as_str(), "p/q");
    assert_eq!(delete("r").path().as_str(), "r");
}

#[test]
fn a_request_defaults_to_no_metadata_and_always_writes_it() {
    let request = CreateChangeset::new(
        vec![id(1)],
        vec![delete("gone")],
        "agent",
        String::from("tidy"),
    );
    assert_eq!(
        (request.author.as_str(), request.message.as_str()),
        ("agent", "tidy")
    );
    assert!(request.metadata.is_empty());
    let encoded = round_trip(&request);
    assert_eq!(
        encoded,
        json!({
            "parents": [id(1).to_string()],
            "changes": [{"op": "delete", "path": "gone"}],
            "author": "agent",
            "message": "tidy",
            "metadata": {},
        })
    );
    // Metadata may be left out of input.
    let mut without = encoded.clone();
    without.as_object_mut().unwrap().remove("metadata");
    let decoded: CreateChangeset = serde_json::from_value(without).unwrap();
    assert_eq!(decoded, request);
    // And travels, sorted by key, when present.
    let mut with = request.clone();
    with.metadata = BTreeMap::from([("z".into(), "1".into()), ("a".into(), "2".into())]);
    let text = serde_json::to_string(&with).unwrap();
    assert!(text.contains(r#""metadata":{"a":"2","z":"1"}"#), "{text}");
}

#[test]
fn a_stored_changeset_sorts_its_changes_by_path_and_keeps_the_rest() {
    let mut request = CreateChangeset::new(
        vec![id(9), id(8)],
        vec![
            upsert("b", 1),
            delete("a/z"),
            upsert("a", 2),
            upsert("a/b", 3),
        ],
        "someone",
        "msg",
    );
    request.metadata.insert("k".into(), "v".into());
    let stored = Changeset::from_request(request.clone(), 1_700_000_000_123);
    let order: Vec<&str> = stored.changes.iter().map(|c| c.path().as_str()).collect();
    assert_eq!(order, ["a", "a/b", "a/z", "b"]);
    assert_eq!(stored.parents, vec![id(9), id(8)]);
    assert_eq!(stored.created_at, 1_700_000_000_123);
    assert_eq!(stored.metadata, request.metadata);
    assert_eq!(
        (stored.author.as_str(), stored.message.as_str()),
        ("someone", "msg")
    );
}

#[test]
fn sorting_keeps_equal_paths_in_their_given_order() {
    let request = CreateChangeset::new(
        vec![],
        vec![delete("p"), upsert("p", 5), delete("p")],
        "a",
        "m",
    );
    let stored = Changeset::from_request(request.clone(), 0);
    assert_eq!(stored.changes, request.changes);
}

#[test]
fn a_stored_changeset_requires_its_metadata_in_json() {
    let stored = Changeset::from_request(
        CreateChangeset::new(vec![], vec![upsert("f", 1)], "a", "m"),
        5,
    );
    let mut encoded = round_trip(&stored);
    assert_eq!(encoded["created_at"], json!(5));
    encoded.as_object_mut().unwrap().remove("metadata");
    assert!(serde_json::from_value::<Changeset>(encoded).is_err());
}

#[test]
fn a_record_is_one_flat_object_of_its_summary_and_its_changeset() {
    let info = ChangesetInfo::new(id(1), 7, id(2));
    assert_eq!((info.id, info.lsn, info.root_tree), (id(1), 7, id(2)));
    let changeset = Changeset::from_request(
        CreateChangeset::new(vec![id(3)], vec![upsert("f", 4)], "a", "m"),
        11,
    );
    let record = ChangesetRecord::new(info, changeset);
    let encoded = round_trip(&record);
    let mut keys: Vec<&str> = encoded
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "author",
            "changes",
            "created_at",
            "id",
            "lsn",
            "message",
            "metadata",
            "parents",
            "root_tree"
        ]
    );
    assert_eq!(record.info, info);
}

#[test]
fn a_summary_is_three_plain_fields() {
    assert_eq!(
        round_trip(&ChangesetInfo::new(id(5), 3, id(6))),
        json!({"id": id(5).to_string(), "lsn": 3, "root_tree": id(6).to_string()})
    );
}

#[test]
fn a_chain_has_parents_for_its_first_item_and_items_without_parents() {
    let item = ChainItem::new(vec![upsert("x", 1)], "bot", "first");
    assert!(item.metadata.is_empty());
    assert_eq!(
        round_trip(&item),
        json!({
            "changes": [{"op": "upsert", "path": "x", "kind": "file", "blob": id(1).to_string()}],
            "author": "bot",
            "message": "first",
            "metadata": {},
        })
    );
    let without: ChainItem =
        serde_json::from_value(json!({"changes": [], "author": "a", "message": "m"})).unwrap();
    assert!(without.metadata.is_empty());
    let chain = CreateChain::new(vec![id(1)], vec![item.clone(), item]);
    let encoded = round_trip(&chain);
    assert_eq!(encoded["parents"], json!([id(1).to_string()]));
    assert_eq!(encoded["changesets"].as_array().unwrap().len(), 2);
    let created = ChainCreated::new(vec![ChangesetInfo::new(id(1), 1, id(2))]);
    assert_eq!(
        round_trip(&created)["changesets"].as_array().unwrap().len(),
        1
    );
}

// ---- transfer, server, failure -------------------------------------------------------------

#[test]
fn transfer_payloads_carry_ids_in_order() {
    let ids = vec![id(3), id(1), id(2)];
    assert_eq!(
        round_trip(&FetchObjects::new(ids.clone())),
        json!({"ids": ids.iter().map(ToString::to_string).collect::<Vec<_>>()})
    );
    assert_eq!(StoredObjects::new(ids.clone()).ids, ids);
    assert_eq!(round_trip(&StoredObjects::new(vec![])), json!({"ids": []}));
}

#[test]
fn server_info_pairs_a_package_version_with_a_protocol_pair() {
    let info = ServerInfo::new(String::from("0.9.1"), (1, 4));
    assert_eq!(
        round_trip(&info),
        json!({"server_version": "0.9.1", "protocol_version": [1, 4]})
    );
    assert_eq!(
        ServerInfo::new("x", PROTOCOL_VERSION).protocol_version,
        PROTOCOL_VERSION
    );
}

#[test]
fn an_error_body_leaves_out_what_it_does_not_have() {
    let plain = ErrorBody::new("NotFound", String::from("no such ref"));
    assert_eq!(
        round_trip(&plain),
        json!({"code": "NotFound", "message": "no such ref"})
    );
    assert!(plain.paths.is_empty() && plain.processed.is_none());
    let conflict =
        ErrorBody::new("MergeConflict", "conflicts").with_paths(vec![path("a"), path("b/c")]);
    assert_eq!(
        round_trip(&conflict),
        json!({"code": "MergeConflict", "message": "conflicts", "paths": ["a", "b/c"]})
    );
    let busy = ErrorBody::new("Unavailable", "busy").with_processed(false);
    assert_eq!(busy.processed, Some(false));
    assert_eq!(
        round_trip(&busy),
        json!({"code": "Unavailable", "message": "busy", "processed": false})
    );
    let both = ErrorBody::new("x", "y")
        .with_paths(vec![path("p")])
        .with_processed(true);
    assert_eq!(round_trip(&both)["processed"], json!(true));
    // Absent fields are fine on input.
    let read: ErrorBody = serde_json::from_value(json!({"code": "c", "message": "m"})).unwrap();
    assert_eq!(read, ErrorBody::new("c", "m"));
    assert!(serde_json::from_value::<ErrorBody>(json!({"code": "c"})).is_err());
}

// ---- refs ----------------------------------------------------------------------------------

#[test]
fn a_ref_value_has_a_name_a_target_and_a_version() {
    let value = RefValue::new(String::from("release/1"), id(4), 12);
    assert_eq!(
        (value.name.as_str(), value.target, value.version),
        ("release/1", id(4), 12)
    );
    assert_eq!(
        round_trip(&value),
        json!({"name": "release/1", "target": id(4).to_string(), "version": 12})
    );
}

#[test]
fn a_listing_request_writes_only_what_was_set() {
    assert_eq!(round_trip(&ListRefs::new()), json!({}));
    assert_eq!(ListRefs::new(), ListRefs::default());
    let mut request = ListRefs::new();
    request.prefix = Some("release".into());
    request.limit = Some(50);
    request.after = Some("release/3".into());
    assert_eq!(
        round_trip(&request),
        json!({"prefix": "release", "limit": 50, "after": "release/3"})
    );
    let partial: ListRefs = serde_json::from_value(json!({"limit": 5})).unwrap();
    assert_eq!(
        (partial.prefix, partial.limit, partial.after),
        (None, Some(5), None)
    );
}

#[test]
fn a_page_names_where_to_continue_only_when_there_is_more() {
    let refs = vec![RefValue::new("a", id(1), 1), RefValue::new("b", id(2), 2)];
    let last = RefPage::new(refs.clone(), None);
    assert_eq!(round_trip(&last).as_object().unwrap().len(), 1);
    let more = RefPage::new(refs, Some("b".into()));
    assert_eq!(round_trip(&more)["next"], json!("b"));
    let read: RefPage = serde_json::from_value(json!({"refs": []})).unwrap();
    assert_eq!((read.refs.len(), read.next), (0, None));
}

#[test]
fn a_swap_always_writes_both_sides_and_none_means_must_not_exist() {
    let create = UpdateRef::new(None, id(1));
    assert_eq!(
        round_trip(&create),
        json!({"expected": null, "new": id(1).to_string()})
    );
    let advance = UpdateRef::new(Some(id(1)), id(2));
    assert_eq!(
        round_trip(&advance),
        json!({"expected": id(1).to_string(), "new": id(2).to_string()})
    );
    let copied = advance;
    assert_eq!(copied, advance, "the type is Copy");
}

// ---- version -------------------------------------------------------------------------------

#[test]
fn a_client_binds_to_the_same_major_with_an_equal_or_newer_minor() {
    let (major, minor) = PROTOCOL_VERSION;
    assert!(is_compatible(PROTOCOL_VERSION));
    assert!(is_compatible((major, minor + 1)));
    assert!(is_compatible((major, minor + 50)));
    assert!(!is_compatible((major + 1, minor)));
    assert!(!is_compatible((major + 1, 0)));
    if major > 0 {
        assert!(!is_compatible((major - 1, minor + 100)));
    }
    if minor > 0 {
        assert!(!is_compatible((major, minor - 1)));
    }
}

#[test]
fn the_protocol_version_is_a_pair_of_small_numbers() {
    let (major, minor) = PROTOCOL_VERSION;
    assert_eq!(major, 1, "this contract is the first major version");
    assert!(minor >= 8);
}
