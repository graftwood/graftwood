//! Unit tests for the protocol version and its bind rule.

use super::{PROTOCOL_VERSION, binds, is_compatible};

#[test]
fn the_shipped_contract_version_is_pinned() {
    assert_eq!(PROTOCOL_VERSION, (1, 8));
}

#[test]
fn the_contract_binds_to_itself() {
    assert!(is_compatible(PROTOCOL_VERSION));
}

#[test]
fn a_newer_minor_on_the_server_side_binds() {
    assert!(is_compatible((1, 8)));
    assert!(is_compatible((1, 97)));
}

#[test]
fn a_phase_2_server_cannot_serve_this_client() {
    // 1.2 adds Rebase, Revert, and Land, which a 1.1 server does not serve.
    assert!(!is_compatible((1, 1)));
}

#[test]
fn a_phase_4_server_cannot_serve_this_client() {
    // 1.3 adds the daemon operations, which a 1.2 server does not serve.
    assert!(!is_compatible((1, 2)));
}

#[test]
fn a_phase_10_client_needs_a_server_that_sheds_with_the_processed_field() {
    // 1.4 adds `processed` to `Unavailable`, which a retrying client relies on.
    assert!(!is_compatible((1, 3)));
}

#[test]
fn a_phase_11_client_needs_a_server_that_pages_list_refs() {
    // 1.5 adds `ListRefs` and its paging, which a 1.4 server does not serve.
    assert!(!is_compatible((1, 4)));
}

#[test]
fn a_phase_15_client_needs_a_server_that_creates_chains() {
    // 1.6 adds `CreateChain`, which a 1.5 server does not serve.
    assert!(!is_compatible((1, 5)));
}

#[test]
fn a_phase_19_client_needs_a_server_that_answers_blame() {
    // 1.7 adds `Blame`, which a 1.6 server does not serve.
    assert!(!is_compatible((1, 6)));
}

#[test]
fn an_older_minor_on_the_server_side_is_rejected() {
    // A client built against 1.7 cannot call a 1.2 server: the operations it names
    // may not be served.
    assert!(!binds((1, 7), (1, 2)));
    assert!(binds((1, 7), (1, 7)));
}

#[test]
fn a_different_major_is_rejected() {
    assert!(!is_compatible((0, 0)));
    assert!(!is_compatible((2, 0)));
    assert!(!is_compatible((2, 97)));
}

#[test]
fn a_phase_21_client_needs_a_server_that_answers_whoami() {
    // 1.8 adds `GET /v1/whoami`, which a 1.7 server does not serve.
    assert!(!is_compatible((1, 7)));
}
