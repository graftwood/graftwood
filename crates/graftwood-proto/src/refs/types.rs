//! The ref payload types.

use serde::{Deserialize, Serialize};

use crate::ObjectId;

/// A ref's current value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RefValue {
    /// The ref's name, such as `main`.
    pub name: String,
    /// The changeset it points at.
    pub target: ObjectId,
    /// Starts at 1 and increases on every move.
    pub version: u64,
}

impl RefValue {
    /// Builds a ref value.
    #[must_use]
    pub fn new(name: impl Into<String>, target: ObjectId, version: u64) -> Self {
        Self {
            name: name.into(),
            target,
            version,
        }
    }
}

/// A request for a page of refs, in name order.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ListRefs {
    /// Lists only refs under this prefix, matched on whole path segments:
    /// `release` lists `release/1` and not `releases`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    /// The most refs to return. A missing limit means the server's maximum, and a
    /// limit above it is lowered to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// The last name of the previous page; the listing resumes after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

impl ListRefs {
    /// A request for the first page of every ref.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

/// One page of refs, in name order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct RefPage {
    /// The refs on this page.
    pub refs: Vec<RefValue>,
    /// The name to pass as `after` to continue; absent on the last page.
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

/// A compare-and-swap request for one ref.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct UpdateRef {
    /// The changeset the caller expects the ref to point at, or `None` if it
    /// expects the ref not to exist.
    pub expected: Option<ObjectId>,
    /// The changeset to point it at.
    pub new: ObjectId,
}

impl UpdateRef {
    /// Builds a swap from `expected` to `new`.
    #[must_use]
    pub fn new(expected: Option<ObjectId>, new: ObjectId) -> Self {
        Self { expected, new }
    }
}
