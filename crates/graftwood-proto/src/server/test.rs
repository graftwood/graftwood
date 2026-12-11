//! Unit tests for server identification.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::ServerInfo;

#[test]
fn the_protocol_version_is_a_two_element_array() {
    let info = ServerInfo::new("2.0.0", (3, 4));
    let text = serde_json::to_string(&info).unwrap();
    assert_eq!(
        text,
        r#"{"server_version":"2.0.0","protocol_version":[3,4]}"#
    );
    assert_eq!(serde_json::from_str::<ServerInfo>(&text).unwrap(), info);
}

#[test]
fn a_wrongly_shaped_version_is_refused() {
    let text = r#"{"server_version":"x","protocol_version":[1]}"#;
    assert!(serde_json::from_str::<ServerInfo>(text).is_err());
    let text = r#"{"server_version":"x","protocol_version":"1.2"}"#;
    assert!(serde_json::from_str::<ServerInfo>(text).is_err());
}
