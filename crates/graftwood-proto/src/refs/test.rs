//! Unit tests pinning the ref payloads' wire forms.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{ListRefs, RefPage, RefValue, UpdateRef};
use crate::ObjectId;

#[test]
fn ref_value_serializes_to_its_wire_form() {
    let id = ObjectId::from_bytes([3; 32]);
    let value = RefValue::new("main", id, 2);
    let encoded = serde_json::to_value(&value).unwrap();
    assert_eq!(
        encoded,
        serde_json::json!({ "name": "main", "target": id.to_string(), "version": 2 })
    );
    assert_eq!(serde_json::from_value::<RefValue>(encoded).unwrap(), value);
}

#[test]
fn update_ref_encodes_an_absent_expectation_as_null() {
    let id = ObjectId::from_bytes([4; 32]);
    let update = UpdateRef::new(None, id);
    let encoded = serde_json::to_value(update).unwrap();
    assert_eq!(
        encoded,
        serde_json::json!({ "expected": null, "new": id.to_string() })
    );
    assert_eq!(
        serde_json::from_value::<UpdateRef>(encoded).unwrap(),
        update
    );
}

#[test]
fn a_list_request_omits_every_field_it_does_not_set() {
    assert_eq!(
        serde_json::to_value(ListRefs::new()).unwrap(),
        serde_json::json!({})
    );
    let mut request = ListRefs::new();
    request.prefix = Some("release".to_owned());
    request.limit = Some(50);
    request.after = Some("release/3".to_owned());
    let encoded = serde_json::to_value(&request).unwrap();
    assert_eq!(
        encoded,
        serde_json::json!({ "prefix": "release", "limit": 50, "after": "release/3" })
    );
    assert_eq!(
        serde_json::from_value::<ListRefs>(encoded).unwrap(),
        request
    );
    // A body written before the fields existed decodes to the same request as none.
    assert_eq!(
        serde_json::from_value::<ListRefs>(serde_json::json!({})).unwrap(),
        ListRefs::new()
    );
}

#[test]
fn a_ref_page_omits_next_on_the_last_page_and_decodes_without_it() {
    let id = ObjectId::from_bytes([5; 32]);
    let last = RefPage::new(vec![RefValue::new("main", id, 1)], None);
    let encoded = serde_json::to_value(&last).unwrap();
    assert_eq!(
        encoded,
        serde_json::json!({ "refs": [{ "name": "main", "target": id.to_string(), "version": 1 }] })
    );
    assert_eq!(serde_json::from_value::<RefPage>(encoded).unwrap(), last);
    let more = RefPage::new(vec![], Some("main".to_owned()));
    assert_eq!(
        serde_json::to_value(&more).unwrap(),
        serde_json::json!({ "refs": [], "next": "main" })
    );
}
