//! Unit tests for repository paths.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::RepoPath;
use super::types::component_violation;

#[test]
fn ordinary_and_dotted_names_are_accepted() {
    for text in [".git", "a.b/c", "x", "..a", "a..", "spaces in/names"] {
        assert_eq!(RepoPath::new(text).unwrap().as_str(), text);
    }
}

#[test]
fn components_are_yielded_in_order() {
    let path = RepoPath::new("one/two/three").unwrap();
    assert_eq!(
        path.components().collect::<Vec<_>>(),
        ["one", "two", "three"]
    );
    assert_eq!(path.to_string(), "one/two/three");
}

#[test]
fn each_component_rule_has_its_message() {
    assert_eq!(component_violation(""), Some("empty component"));
    assert_eq!(component_violation("."), Some("`.` or `..` component"));
    assert_eq!(component_violation(".."), Some("`.` or `..` component"));
    assert_eq!(component_violation("a\0"), Some("component contains NUL"));
    assert_eq!(component_violation("a/b"), Some("component contains `/`"));
    assert_eq!(
        component_violation(&"z".repeat(256)),
        Some("component longer than 255 bytes")
    );
    assert_eq!(component_violation(&"z".repeat(255)), None);
}

#[test]
fn the_whole_length_is_judged_before_any_component() {
    let long = format!("{}//", "q/".repeat(2100));
    let err = RepoPath::new(long.clone()).unwrap_err();
    assert_eq!(err.rule, "path longer than 4096 bytes");
    assert_eq!(err.path, long);
}

#[test]
fn the_leftmost_broken_component_decides() {
    assert_eq!(
        RepoPath::new("ok/./\0").unwrap_err().rule,
        "`.` or `..` component"
    );
    assert_eq!(RepoPath::new("//..").unwrap_err().rule, "empty component");
}

#[test]
fn the_error_display_quotes_the_path() {
    assert_eq!(
        RepoPath::new("a//b").unwrap_err().to_string(),
        "invalid path \"a//b\": empty component"
    );
}

#[test]
fn json_decoding_applies_the_rules() {
    let ok: RepoPath = serde_json::from_str("\"a/b\"").unwrap();
    assert_eq!(serde_json::to_string(&ok).unwrap(), "\"a/b\"");
    let err = serde_json::from_str::<RepoPath>("\"/a\"").unwrap_err();
    assert!(err.to_string().contains("empty component"), "{err}");
    assert!(serde_json::from_str::<RepoPath>("[]").is_err());
}
