//! Refs are intentionally rare (main and release branches). Moving one is a
//! compare-and-swap, separate from changeset creation.

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RefName(pub String);
