//! Definitions for object transfer payloads.

use serde::{Deserialize, Serialize};

use crate::ObjectId;

/// A request for objects, named in the order they are wanted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct FetchObjects {
    /// The wanted objects.
    pub ids: Vec<ObjectId>,
}

impl FetchObjects {
    /// Builds a request.
    #[must_use]
    pub fn new(ids: Vec<ObjectId>) -> Self {
        Self { ids }
    }
}

/// The reply to an upload: the id computed for each object, in upload order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StoredObjects {
    /// The computed ids.
    pub ids: Vec<ObjectId>,
}

impl StoredObjects {
    /// Builds a reply.
    #[must_use]
    pub fn new(ids: Vec<ObjectId>) -> Self {
        Self { ids }
    }
}
