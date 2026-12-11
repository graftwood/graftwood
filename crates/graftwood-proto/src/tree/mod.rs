//! Tree entries: one named child of a directory and what it points at.

mod types;

pub use types::{EntryKind, TreeEntry};

#[cfg(test)]
mod test;
