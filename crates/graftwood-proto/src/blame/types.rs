//! The blame payloads.

use serde::{Deserialize, Serialize};

use crate::ObjectId;

/// Consecutive lines of a file that one changeset last wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BlameRun {
    /// The first line, counting from 1.
    pub start: u32,
    /// How many lines the run holds.
    pub lines: u32,
    /// The changeset that last wrote them.
    pub changeset: ObjectId,
}

impl BlameRun {
    /// Builds a run.
    #[must_use]
    pub fn new(start: u32, lines: u32, changeset: ObjectId) -> Self {
        Self {
            start,
            lines,
            changeset,
        }
    }
}

/// The answer to a blame request: every line of the file, in runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct BlameResponse {
    /// How many lines the file has.
    pub lines: u32,
    /// The runs, in line order, covering every line exactly once.
    pub runs: Vec<BlameRun>,
}

impl BlameResponse {
    /// Builds an answer.
    #[must_use]
    pub fn new(lines: u32, runs: Vec<BlameRun>) -> Self {
        Self { lines, runs }
    }
}
