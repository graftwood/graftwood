//! Checks every error's message and wire code.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use graftwood_proto::{ObjectId, RepoPath};

use super::Error;

fn id(fill: u8) -> ObjectId {
    ObjectId::from_bytes([fill; 32])
}

fn path(text: &str) -> RepoPath {
    RepoPath::new(text).unwrap()
}

#[test]
fn each_variant_displays_its_text_and_reports_its_code() {
    let cases = [
        (
            Error::InvalidChange {
                path: "a".into(),
                rule: "why",
            },
            "invalid change at \"a\": why".to_owned(),
            "InvalidChange",
        ),
        (
            Error::NotFound(id(0x3c)),
            format!("object {} not found", id(0x3c)),
            "NotFound",
        ),
        (
            Error::NoSuchRef("r".into()),
            "ref \"r\" not found".to_owned(),
            "NotFound",
        ),
        (
            Error::CorruptObject {
                expected: id(0x71),
                actual: id(0x72),
            },
            format!("object {} hashes to {}", id(0x71), id(0x72)),
            "CorruptObject",
        ),
        (
            Error::Malformed {
                what: "frame",
                reason: "cut short",
            },
            "malformed frame: cut short".to_owned(),
            "Malformed",
        ),
        (
            Error::NoSuchPath {
                changeset: id(3),
                path: path("x/y"),
            },
            format!("path \"x/y\" not found in changeset {}", id(3)),
            "NotFound",
        ),
        (
            Error::LimitExceeded { limit: 9 },
            "limit exceeded: at most 9".to_owned(),
            "LimitExceeded",
        ),
        (
            Error::InvalidArgument {
                reason: "no".into(),
            },
            "invalid argument: no".to_owned(),
            "InvalidArgument",
        ),
        (
            Error::NotOnFirstParentLine { until: id(4) },
            format!("{} is not on the first-parent line being walked", id(4)),
            "NotOnFirstParentLine",
        ),
        (
            Error::Storage {
                operation: "get",
                message: "gone".into(),
            },
            "storage failed during get: gone".to_owned(),
            "StorageError",
        ),
        (
            Error::CorruptStore {
                reason: "hole".into(),
            },
            "corrupt store: hole".to_owned(),
            "CorruptStore",
        ),
    ];
    for (error, text, code) in cases {
        assert_eq!(error.to_string(), text);
        assert_eq!(error.code(), code);
    }
}

#[test]
fn a_ref_conflict_names_the_current_target_or_nothing() {
    let held = Error::RefConflict {
        name: "main".into(),
        current: Some(id(5)),
    };
    assert_eq!(
        held.to_string(),
        format!("ref \"main\" conflict: it points at {}", id(5))
    );
    let absent = Error::RefConflict {
        name: "main".into(),
        current: None,
    };
    assert_eq!(
        absent.to_string(),
        "ref \"main\" conflict: it points at nothing"
    );
    assert_eq!(absent.code(), "RefConflict");
}

#[test]
fn merge_conflicts_count_and_list_their_paths() {
    let one = Error::MergeConflict {
        paths: vec![path("a")],
    };
    assert_eq!(one.to_string(), "1 path conflicts: a");
    let many = Error::MergeConflict {
        paths: vec![path("a"), path("b/c"), path("d")],
    };
    assert_eq!(many.to_string(), "3 paths conflict: a, b/c, d");
    assert_eq!(many.code(), "MergeConflict");
}

#[test]
fn a_path_error_converts_and_is_shown_as_itself() {
    let inner = RepoPath::new("a//b").unwrap_err();
    let shown = inner.to_string();
    let error = Error::from(inner);
    assert_eq!(error.to_string(), shown);
    assert_eq!(error.code(), "InvalidPath");
}

#[test]
fn a_chain_error_takes_the_code_of_the_failure_inside() {
    let error = Error::InChain {
        index: 2,
        source: Box::new(Error::InChain {
            index: 0,
            source: Box::new(Error::NoSuchRef("r".into())),
        }),
    };
    assert_eq!(error.code(), "NotFound");
    assert_eq!(
        error.to_string(),
        "changeset 2 of the chain: changeset 0 of the chain: ref \"r\" not found"
    );
}
