//! Unit tests pinning the blame payloads' wire forms.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{BlameResponse, BlameRun};
use crate::ObjectId;

#[test]
fn a_response_serializes_to_its_wire_form_and_round_trips() {
    let id = ObjectId::from_bytes([7; 32]);
    let response = BlameResponse::new(3, vec![BlameRun::new(1, 2, id), BlameRun::new(3, 1, id)]);
    let encoded = serde_json::to_value(&response).unwrap();
    assert_eq!(
        encoded,
        serde_json::json!({ "lines": 3, "runs": [
            { "start": 1, "lines": 2, "changeset": id.to_string() },
            { "start": 3, "lines": 1, "changeset": id.to_string() },
        ]})
    );
    assert_eq!(
        serde_json::from_value::<BlameResponse>(encoded).unwrap(),
        response
    );
    let empty = BlameResponse::new(0, vec![]);
    assert_eq!(
        serde_json::to_value(&empty).unwrap(),
        serde_json::json!({ "lines": 0, "runs": [] })
    );
}
