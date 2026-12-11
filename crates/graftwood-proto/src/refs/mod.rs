//! Refs: named pointers to objects, and the payloads for listing and moving them.

mod types;

pub use types::{ListRefs, RefPage, RefValue, UpdateRef};

#[cfg(test)]
mod test;
