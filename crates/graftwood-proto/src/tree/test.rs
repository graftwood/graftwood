//! Unit tests for tree entries.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{EntryKind, TreeEntry};
use crate::ObjectId;

#[test]
fn an_entry_round_trips_through_json() {
    let entry = TreeEntry::new("lib", EntryKind::Tree, ObjectId::from_bytes([2; 32]));
    let text = serde_json::to_string(&entry).unwrap();
    assert!(
        text.starts_with(r#"{"name":"lib","kind":"tree","id":""#),
        "{text}"
    );
    assert_eq!(serde_json::from_str::<TreeEntry>(&text).unwrap(), entry);
}

#[test]
fn an_unknown_kind_is_refused() {
    let id = ObjectId::from_bytes([0; 32]);
    let text = format!(r#"{{"name":"x","kind":"socket","id":"{id}"}}"#);
    assert!(serde_json::from_str::<TreeEntry>(&text).is_err());
}

#[test]
fn a_missing_field_is_refused() {
    assert!(serde_json::from_str::<TreeEntry>(r#"{"name":"x","kind":"file"}"#).is_err());
}
