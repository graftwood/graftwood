//! Unit tests for object ids and kinds.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{ObjectId, ObjectKind, ParseIdError};

fn ascending_id() -> ObjectId {
    let mut raw = [0_u8; 32];
    for (slot, step) in raw.iter_mut().zip(0_u8..) {
        *slot = step.wrapping_mul(8);
    }
    ObjectId::from_bytes(raw)
}

#[test]
fn text_form_survives_a_parse() {
    let original = ascending_id();
    let reparsed: ObjectId = original.to_string().parse().unwrap();
    assert_eq!(reparsed, original);
    assert_eq!(original.as_bytes()[1], 8);
}

#[test]
fn debug_wraps_the_text_form() {
    let id = ObjectId::from_bytes([0xa5; 32]);
    assert_eq!(format!("{id:?}"), format!("ObjectId({})", "a5".repeat(32)));
}

#[test]
fn wrong_length_is_reported_in_bytes_before_digits() {
    assert_eq!("g".parse::<ObjectId>(), Err(ParseIdError::Length(1)));
    assert_eq!(
        format!("{}é", "0".repeat(62)).parse::<ObjectId>(),
        Err(ParseIdError::Digit('é'))
    );
}

#[test]
fn uppercase_and_stray_characters_name_the_first_offender() {
    let mut text = "1".repeat(64);
    text.replace_range(5..6, "F");
    assert_eq!(text.parse::<ObjectId>(), Err(ParseIdError::Digit('F')));
    assert_eq!(
        "-".repeat(64).parse::<ObjectId>(),
        Err(ParseIdError::Digit('-'))
    );
}

#[test]
fn error_messages_are_lowercase_sentences() {
    assert_eq!(
        ParseIdError::Length(9).to_string(),
        "object id must be 64 characters, got 9"
    );
    assert_eq!(
        ParseIdError::Digit('x').to_string(),
        "object id holds 'x', not a lowercase hex digit"
    );
}

#[test]
fn json_form_is_the_text_and_rejects_bad_text() {
    let id = ascending_id();
    let json = serde_json::to_string(&id).unwrap();
    assert_eq!(json, format!("\"{id}\""));
    assert_eq!(serde_json::from_str::<ObjectId>(&json).unwrap(), id);
    let err = serde_json::from_str::<ObjectId>("\"abc\"").unwrap_err();
    assert!(err.to_string().contains("got 3"), "{err}");
    assert!(serde_json::from_str::<ObjectId>("null").is_err());
}

#[test]
fn kinds_know_their_names() {
    for kind in [ObjectKind::Blob, ObjectKind::Tree, ObjectKind::Changeset] {
        let json = serde_json::to_string(&kind).unwrap();
        assert_eq!(json, format!("\"{}\"", kind.name()));
        assert_eq!(serde_json::from_str::<ObjectKind>(&json).unwrap(), kind);
    }
    assert!(serde_json::from_str::<ObjectKind>("\"commit\"").is_err());
}
