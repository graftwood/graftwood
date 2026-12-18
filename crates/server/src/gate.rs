//! Asking before a ref moves (task 7.7, ADR 0051).
//!
//! Landing needs no lock and no queue: changes land one after another on
//! `main` as fast as the compare-and-swap lets them, and tests run after the
//! fact, on what landed. That suits `main`. A ref that a deployment follows
//! (`release/*`) needs the opposite: nothing should move it until something
//! has vouched for the changeset. A gate is that voucher. Before a ref it
//! covers moves, the server asks it, and the ref stays where it is unless the
//! answer is yes. A gate is a hook, not a queue: it is asked about one move at
//! a time and holds nothing.

use std::sync::Arc;
use std::time::Duration;

use graftwood_core::{ChangesetId, RefName, RepoId};
use serde_json::json;

use crate::webhook::{HttpSender, Sender};

/// A move being asked about.
#[derive(Clone, Debug)]
pub struct GateRequest<'a> {
    pub repo: &'a RepoId,
    pub name: &'a RefName,
    pub old: Option<ChangesetId>,
    /// `None` when the ref is being deleted.
    pub new: Option<ChangesetId>,
}

/// The answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// Not this change, and the reason, which the caller is told.
    Deny(String),
    /// The gate could not be asked. Nothing moves, and trying again is right.
    Unavailable(String),
}

pub trait RefGate: Send + Sync {
    fn check(&self, request: &GateRequest<'_>) -> Verdict;
}

/// One gate: the refs it covers and where to ask.
pub struct HttpGate {
    pub refs: Vec<String>,
    pub url: String,
    pub secret: Option<Vec<u8>>,
    /// Let moves through when the gate cannot be reached, instead of holding
    /// them. Off unless asked for: a gate that fails open is not a gate.
    pub fail_open: bool,
}

/// All the configured gates. Every gate that covers a ref must allow a move.
pub struct Gates {
    gates: Vec<HttpGate>,
    sender: Arc<dyn Sender>,
}

impl Gates {
    pub fn new(gates: Vec<HttpGate>, sender: Arc<dyn Sender>) -> Self {
        Self { gates, sender }
    }

    pub fn http(gates: Vec<HttpGate>, timeout: Duration) -> Self {
        Self::new(gates, Arc::new(HttpSender::new(timeout)))
    }

    fn ask(&self, gate: &HttpGate, request: &GateRequest<'_>) -> Verdict {
        let body = serde_json::to_vec(&json!({
            "version": crate::webhook::PAYLOAD_VERSION,
            "event": "ref.gate",
            "repo": request.repo.as_str(),
            "ref": request.name.as_str(),
            "old": request.old.as_ref().map(|i| i.to_hex()),
            "new": request.new.as_ref().map(|i| i.to_hex()),
        }))
        .expect("JSON values serialize");
        let mut headers = vec![
            ("Content-Type", "application/json".to_owned()),
            ("X-Graftwood-Event", "ref.gate".to_owned()),
        ];
        if let Some(secret) = &gate.secret {
            headers.push(("X-Graftwood-Signature", crate::webhook::sign(secret, &body)));
        }
        let verdict = match self.sender.post(&gate.url, &headers, &body) {
            Ok(a) if (200..300).contains(&a.status) => Verdict::Allow,
            // The gate looked and said no. 403 is the usual way; 409 and 422
            // are what a service that tracks state tends to answer.
            Ok(a) if matches!(a.status, 403 | 409 | 422) => {
                let reason = a.body.trim();
                Verdict::Deny(if reason.is_empty() {
                    "the gate refused this move".to_owned()
                } else {
                    reason.chars().take(500).collect()
                })
            }
            Ok(a) => Verdict::Unavailable(format!("the gate answered {}", a.status)),
            Err(e) => Verdict::Unavailable(e),
        };
        match verdict {
            Verdict::Unavailable(why) if gate.fail_open => {
                tracing::warn!(url = %gate.url, "the gate is not answering, letting the move through: {why}");
                Verdict::Allow
            }
            other => other,
        }
    }
}

impl RefGate for Gates {
    fn check(&self, request: &GateRequest<'_>) -> Verdict {
        for gate in &self.gates {
            if !crate::webhook::matches(&gate.refs, request.name.as_str()) {
                continue;
            }
            match self.ask(gate, request) {
                Verdict::Allow => {}
                other => return other,
            }
        }
        Verdict::Allow
    }
}
