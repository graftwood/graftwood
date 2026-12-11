//! Blame: which changeset last wrote each line of a file
//! (`docs/specs/graftwood-blame.md`).

mod types;

pub use types::{BlameResponse, BlameRun};

#[cfg(test)]
mod test;
