//! Definitions for ref payloads.

use serde::{Deserialize, Serialize};

use crate::ObjectId;

/// A ref as stored: a name, the object it points at, and a version counter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RefValue {
    /// The ref's name.
    pub name: String,
    /// The object it points at.
    pub target: ObjectId,
    /// How many times it has moved.
    pub version: u64,
}

impl RefValue {
    /// Creates a ref value from its three parts.
    #[must_use]
    pub fn new(name: impl Into<String>, target: ObjectId, version: u64) -> Self {
        Self {
            name: name.into(),
            target,
            version,
        }
    }
}

/// A request to list refs; every field that is unset is left out of the JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ListRefs {
    /// Only refs under this prefix, which matches whole path segments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// The most refs to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Where to resume, taken from a previous page's `next`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

impl ListRefs {
    /// An unfiltered request.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

/// One page of refs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RefPage {
    /// The refs on this page.
    pub refs: Vec<RefValue>,
    /// Where to resume, or `None` on the last page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
}

impl RefPage {
    /// Builds a page.
    #[must_use]
    pub fn new(refs: Vec<RefValue>, next: Option<String>) -> Self {
        Self { refs, next }
    }
}

/// A compare-and-swap of a ref's target. Both sides are always written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct UpdateRef {
    /// The target the ref must have now, or `None` if it must not exist.
    pub expected: Option<ObjectId>,
    /// The target to give it.
    pub new: ObjectId,
}

impl UpdateRef {
    /// Builds a swap.
    #[must_use]
    pub fn new(expected: Option<ObjectId>, new: ObjectId) -> Self {
        Self { expected, new }
    }
}
