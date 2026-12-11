//! Unit tests for object transfer payloads.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{FetchObjects, StoredObjects};
use crate::ObjectId;

#[test]
fn order_is_preserved_through_json() {
    let ids: Vec<ObjectId> = [9, 1, 5].map(|n| ObjectId::from_bytes([n; 32])).to_vec();
    let fetch = FetchObjects::new(ids.clone());
    let text = serde_json::to_string(&fetch).unwrap();
    assert_eq!(
        serde_json::from_str::<FetchObjects>(&text).unwrap().ids,
        ids
    );
    let stored = StoredObjects::new(ids);
    let text = serde_json::to_string(&stored).unwrap();
    assert_eq!(
        serde_json::from_str::<StoredObjects>(&text).unwrap(),
        stored
    );
}

#[test]
fn a_bad_id_or_a_missing_list_is_refused() {
    assert!(serde_json::from_str::<FetchObjects>(r#"{"ids":["nope"]}"#).is_err());
    assert!(serde_json::from_str::<StoredObjects>("{}").is_err());
}
