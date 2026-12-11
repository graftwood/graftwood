//! Unit tests for changes and changesets.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{
    ChainCreated, ChainItem, Change, Changeset, ChangesetInfo, ChangesetRecord, CreateChain,
    CreateChangeset,
};
use crate::{EntryKind, ObjectId, RepoPath};

fn id(n: u8) -> ObjectId {
    ObjectId::from_bytes([n; 32])
}

fn gone(p: &str) -> Change {
    Change::Delete {
        path: RepoPath::new(p).unwrap(),
    }
}

fn put(p: &str, n: u8) -> Change {
    Change::Upsert {
        path: RepoPath::new(p).unwrap(),
        kind: EntryKind::Executable,
        blob: id(n),
    }
}

#[test]
fn a_change_reports_its_path_and_round_trips() {
    for change in [gone("a"), put("b/c", 1)] {
        let text = serde_json::to_string(&change).unwrap();
        assert_eq!(serde_json::from_str::<Change>(&text).unwrap(), change);
    }
    assert_eq!(put("b/c", 1).path().as_str(), "b/c");
    assert_eq!(gone("z").path().as_str(), "z");
}

#[test]
fn an_unknown_or_missing_operation_is_refused() {
    assert!(serde_json::from_str::<Change>(r#"{"op":"move","path":"a"}"#).is_err());
    assert!(serde_json::from_str::<Change>(r#"{"path":"a"}"#).is_err());
    assert!(serde_json::from_str::<Change>(r#"{"op":"delete","path":"a//b"}"#).is_err());
}

#[test]
fn storing_a_request_orders_changes_and_keeps_ties_stable() {
    let mut request = CreateChangeset::new(
        vec![id(1)],
        vec![put("m", 1), gone("c"), put("m", 2), gone("a")],
        "me",
        "go",
    );
    request.metadata.insert("k".into(), "v".into());
    let kept = Changeset::from_request(request, 7_001);
    assert_eq!(
        kept.changes,
        vec![gone("a"), gone("c"), put("m", 1), put("m", 2)]
    );
    assert_eq!((kept.created_at, kept.metadata.len()), (7_001, 1));
}

#[test]
fn a_request_may_omit_metadata_but_a_stored_changeset_may_not() {
    let request: CreateChangeset =
        serde_json::from_str(r#"{"parents":[],"changes":[],"author":"a","message":"m"}"#).unwrap();
    assert!(request.metadata.is_empty());
    let stored = r#"{"parents":[],"changes":[],"author":"a","message":"m","created_at":1}"#;
    assert!(serde_json::from_str::<Changeset>(stored).is_err());
}

#[test]
fn a_record_flattens_both_halves() {
    let info = ChangesetInfo::new(id(1), 2, id(3));
    let set = Changeset::from_request(CreateChangeset::new(vec![], vec![], "a", "m"), 9);
    let record = ChangesetRecord::new(info, set);
    let value = serde_json::to_value(&record).unwrap();
    assert_eq!(value.as_object().unwrap().len(), 9);
    assert_eq!(
        serde_json::from_value::<ChangesetRecord>(value).unwrap(),
        record
    );
}

#[test]
fn chain_types_round_trip_and_default_metadata() {
    let item = ChainItem::new(vec![gone("a")], "bot", "one");
    let chain = CreateChain::new(vec![id(5)], vec![item]);
    let text = serde_json::to_string(&chain).unwrap();
    assert_eq!(serde_json::from_str::<CreateChain>(&text).unwrap(), chain);
    let bare: ChainItem =
        serde_json::from_str(r#"{"changes":[],"author":"a","message":"m"}"#).unwrap();
    assert!(bare.metadata.is_empty());
    let created = ChainCreated::new(vec![ChangesetInfo::new(id(1), 1, id(2))]);
    let text = serde_json::to_string(&created).unwrap();
    assert_eq!(
        serde_json::from_str::<ChainCreated>(&text).unwrap(),
        created
    );
}
