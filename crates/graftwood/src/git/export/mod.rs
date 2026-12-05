//! Exporting a ref's history as git commits.
//!
//! [`plan`] decides, as a pure function of one changeset, what its commit
//! is: an existing commit to reuse or the steps that build a new one. [`notes`]
//! keeps the commit-to-changeset map in the repository.

mod notes;
mod plan;
