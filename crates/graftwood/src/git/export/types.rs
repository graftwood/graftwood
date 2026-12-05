//! What an export is asked to do and what it reports.

use graftwood_core::ObjectId;

use super::plan::{Options, Reason, Skip};

/// How many changesets one window holds unless told otherwise.
pub(crate) const DEFAULT_WINDOW: usize = 500;

/// What `gw git export` was asked to do.
#[derive(Debug, Clone)]
pub(crate) struct Settings {
    /// The Graftwood ref to export.
    pub(crate) ref_name: String,
    /// The git branch that follows it, without `refs/heads/`.
    pub(crate) branch: String,
    /// Idents and the exported prefix.
    pub(crate) options: Options,
    /// Fail before writing anything if a path would be left out.
    pub(crate) strict: bool,
    /// Build every tree from the snapshot instead of from the parent's.
    pub(crate) verify: bool,
    /// Plan and report, and write nothing.
    pub(crate) dry_run: bool,
    /// How many changesets are written, and then recorded in the branch and
    /// the notes, together. A killed export resumes from the last window.
    pub(crate) window: usize,
}

/// What an export did, or with `--dry-run` would do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Summary {
    /// The ref's target.
    pub(crate) ref_tip: ObjectId,
    /// Changesets considered.
    pub(crate) changesets: usize,
    /// New commits written.
    pub(crate) built: usize,
    /// Changesets mapped to a commit the repository already had.
    pub(crate) reused: usize,
    /// Changesets that left the exported prefix alone and made no commit.
    pub(crate) unchanged: usize,
    /// The paths left out.
    pub(crate) skips: Vec<Skip>,
    /// The branch's tip commit when the export ended, or would end.
    pub(crate) branch_tip: Option<String>,
    /// Whether the export started from the root because the branch tip had no
    /// note.
    pub(crate) recomputed: bool,
    /// Whether nothing was written because `--dry-run` was given.
    pub(crate) dry_run: bool,
}

impl Summary {
    /// How many paths were left out for `reason`.
    pub(crate) fn skipped(&self, reason: Reason) -> usize {
        self.skips
            .iter()
            .filter(|skip| skip.reason == reason)
            .count()
    }
}
