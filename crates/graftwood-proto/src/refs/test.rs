//! Unit tests for ref payloads.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{ListRefs, RefPage, RefValue, UpdateRef};
use crate::ObjectId;

fn id(n: u8) -> ObjectId {
    ObjectId::from_bytes([n; 32])
}

#[test]
fn an_empty_listing_request_is_an_empty_object() {
    let text = serde_json::to_string(&ListRefs::new()).unwrap();
    assert_eq!(text, "{}");
    assert_eq!(
        serde_json::from_str::<ListRefs>("{}").unwrap(),
        ListRefs::new()
    );
}

#[test]
fn a_listing_request_keeps_what_was_set() {
    let mut request = ListRefs::new();
    request.limit = Some(3);
    request.prefix = Some("rel".into());
    let text = serde_json::to_string(&request).unwrap();
    assert_eq!(text, r#"{"prefix":"rel","limit":3}"#);
    assert!(serde_json::from_str::<ListRefs>(r#"{"limit":-1}"#).is_err());
}

#[test]
fn a_page_leaves_out_a_missing_continuation() {
    let value = RefValue::new("main", id(1), 4);
    let last = RefPage::new(vec![value.clone()], None);
    assert!(!serde_json::to_string(&last).unwrap().contains("next"));
    let more = RefPage::new(vec![value], Some("main".into()));
    let text = serde_json::to_string(&more).unwrap();
    assert_eq!(serde_json::from_str::<RefPage>(&text).unwrap(), more);
}

#[test]
fn a_swap_writes_null_for_a_ref_that_must_not_exist() {
    let create = UpdateRef::new(None, id(2));
    let text = serde_json::to_string(&create).unwrap();
    assert!(text.starts_with(r#"{"expected":null,"new":""#), "{text}");
    assert_eq!(serde_json::from_str::<UpdateRef>(&text).unwrap(), create);
    assert!(
        serde_json::from_str::<UpdateRef>(&format!(r#"{{"new":"{}"}}"#, id(2)))
            .is_ok_and(|u| u.expected.is_none())
    );
}

#[test]
fn a_ref_value_needs_every_field() {
    assert!(serde_json::from_str::<RefValue>(r#"{"name":"x","version":1}"#).is_err());
}
