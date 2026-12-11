//! Definitions for failure reporting.

use serde::{Deserialize, Serialize};

use crate::RepoPath;

/// The body of an unsuccessful reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ErrorBody {
    /// A short machine-readable name for the failure.
    pub code: String,
    /// A human-readable explanation.
    pub message: String,
    /// The paths the failure is about; left out when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<RepoPath>,
    /// Whether the call reached the engine. `Some(false)` means a tier
    /// refused before forwarding, so a write may safely be repeated; `None`
    /// means it is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processed: Option<bool>,
}

impl ErrorBody {
    /// Builds a body with no paths and an unknown `processed` state.
    #[must_use]
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            paths: Vec::new(),
            processed: None,
        }
    }

    /// Records whether the call was processed.
    #[must_use]
    pub fn with_processed(mut self, processed: bool) -> Self {
        self.processed = Some(processed);
        self
    }

    /// Names the paths the failure concerns.
    #[must_use]
    pub fn with_paths(mut self, paths: Vec<RepoPath>) -> Self {
        self.paths = paths;
        self
    }
}
