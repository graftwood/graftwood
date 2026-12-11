//! Unit tests for failure reporting.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::ErrorBody;
use crate::RepoPath;

#[test]
fn optional_parts_are_written_only_when_present() {
    let bare = ErrorBody::new("Boom", "it broke");
    assert_eq!(
        serde_json::to_string(&bare).unwrap(),
        r#"{"code":"Boom","message":"it broke"}"#
    );
    let full = bare
        .with_paths(vec![RepoPath::new("a/b").unwrap()])
        .with_processed(false);
    let text = serde_json::to_string(&full).unwrap();
    assert_eq!(
        text,
        r#"{"code":"Boom","message":"it broke","paths":["a/b"],"processed":false}"#
    );
    assert_eq!(serde_json::from_str::<ErrorBody>(&text).unwrap(), full);
}

#[test]
fn absent_parts_read_as_empty_and_required_parts_are_required() {
    let read: ErrorBody = serde_json::from_str(r#"{"code":"c","message":"m"}"#).unwrap();
    assert_eq!(read.paths.len(), 0);
    assert_eq!(read.processed, None);
    assert!(serde_json::from_str::<ErrorBody>(r#"{"message":"m"}"#).is_err());
    assert!(
        serde_json::from_str::<ErrorBody>(r#"{"code":"c","message":"m","paths":["/"]}"#).is_err()
    );
}
