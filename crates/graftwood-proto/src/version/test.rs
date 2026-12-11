//! Unit tests for the binding rule.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{PROTOCOL_VERSION, can_bind, is_compatible};

#[test]
fn equal_majors_need_an_equal_or_newer_server_minor() {
    assert!(can_bind((2, 3), (2, 3)));
    assert!(can_bind((2, 3), (2, 9)));
    assert!(!can_bind((2, 3), (2, 2)));
}

#[test]
fn different_majors_never_bind() {
    assert!(!can_bind((2, 3), (3, 3)));
    assert!(!can_bind((2, 3), (1, 99)));
    assert!(!can_bind((0, 0), (1, 0)));
}

#[test]
fn the_public_check_uses_the_crate_version() {
    let same = is_compatible(PROTOCOL_VERSION);
    assert!(same);
    assert!(!is_compatible((PROTOCOL_VERSION.0 + 1, PROTOCOL_VERSION.1)));
}
