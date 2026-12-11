//! Repository paths: relative, `/`-separated names that are checked when they are built.

mod types;

pub use types::{PathError, RepoPath};

#[cfg(test)]
mod test;
