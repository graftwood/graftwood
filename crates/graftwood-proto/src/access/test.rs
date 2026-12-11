//! Unit tests pinning the access-control payloads' wire forms.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{PrincipalInfo, WhoAmI};

#[test]
fn an_answer_serializes_to_its_wire_form_and_round_trips() {
    let answer = WhoAmI::new(
        Some(PrincipalInfo::new("ci-bot", "agent")),
        vec!["read".into(), "land:main".into()],
        vec!["services/api".into()],
        Some(1_800_000_000_000),
    );
    let encoded = serde_json::to_value(&answer).unwrap();
    assert_eq!(
        encoded,
        serde_json::json!({
            "principal": { "id": "ci-bot", "kind": "agent" },
            "scopes": ["read", "land:main"],
            "paths": ["services/api"],
            "expires": 1_800_000_000_000_u64,
        })
    );
    assert_eq!(serde_json::from_value::<WhoAmI>(encoded).unwrap(), answer);
}

#[test]
fn an_open_server_names_nobody_and_allows_everything() {
    let open = WhoAmI::open();
    assert_eq!(
        serde_json::to_value(&open).unwrap(),
        serde_json::json!({
            "principal": null,
            "scopes": ["read", "write", "land:*"],
            "paths": [],
            "expires": null,
        })
    );
}
