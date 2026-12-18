//! Reading git repositories for import (ADR 0070).
//!
//! The reader runs the real `git` binary with plumbing commands rather than
//! linking a git library. It streams commits in topological order and reads
//! one commit object at a time, so a large history does not have to fit in
//! memory.

mod blobs;
mod changes;
mod error;
mod export;
mod plan;
mod reader;
mod refs;
mod verify;

pub use blobs::{BlobReader, FetchedBlob};
pub use changes::{
    ChangesetText, MAX_AUTHOR_BYTES, MAX_MESSAGE_BYTES, Omitted, PreparedChange, RawChange,
    Translated, changeset_text, git_file_mode, mapped_parents, translate_changes,
};
pub use error::GitError;
pub use export::{ExportChange, FastImport};
pub use plan::{ImportPlan, RefTip, Rewritten, plan_import};
pub use reader::{Commit, Commits, GitRepository};
pub use refs::{GitRef, GitRefKind, graftwood_ref};
pub use verify::RawTreeEntry;
