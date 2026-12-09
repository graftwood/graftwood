//! The error body type.

use serde::{Deserialize, Serialize};

use crate::RepoPath;

/// A machine-readable code and a human-readable message, plus the paths a
/// `MergeConflict` names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ErrorBody {
    /// The error variant, such as `RefConflict` or `NotFound`.
    pub code: String,
    /// What went wrong, for people.
    pub message: String,
    /// The conflicting paths, in path order, for a `MergeConflict`; empty, and
    /// absent from the JSON, for every other error.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<RepoPath>,
    /// On `Unavailable`: `Some(false)` when the tier refused the request
    /// before forwarding or running it, so a write may be repeated. Absent
    /// means unknown, and a client must not repeat a write blindly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processed: Option<bool>,
}

impl ErrorBody {
    /// Builds an error body.
    #[must_use]
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            paths: Vec::new(),
            processed: None,
        }
    }

    /// The same body, saying whether the request was processed.
    #[must_use]
    pub fn with_processed(mut self, processed: bool) -> Self {
        self.processed = Some(processed);
        self
    }

    /// The same body, naming `paths`.
    #[must_use]
    pub fn with_paths(mut self, paths: Vec<RepoPath>) -> Self {
        self.paths = paths;
        self
    }
}
