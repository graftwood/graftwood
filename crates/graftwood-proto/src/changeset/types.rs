//! Definitions for changes and changesets.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{EntryKind, ObjectId, RepoPath};

/// One edit to one file path.
///
/// On the wire a change is an object tagged by its `op` field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Change {
    /// Create a file, or replace its contents.
    Upsert {
        /// Where the file lives.
        path: RepoPath,
        /// The file's kind; callers must not use [`EntryKind::Tree`], though
        /// the type does not check.
        kind: EntryKind,
        /// The blob holding the new contents.
        blob: ObjectId,
    },
    /// Remove a file.
    Delete {
        /// The file to remove.
        path: RepoPath,
    },
}

impl Change {
    /// The path this change touches, whichever variant it is.
    #[must_use]
    pub fn path(&self) -> &RepoPath {
        match self {
            Self::Upsert { path, .. } | Self::Delete { path } => path,
        }
    }
}

/// A request to record a new changeset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CreateChangeset {
    /// The changesets this one builds on.
    pub parents: Vec<ObjectId>,
    /// The edits to apply.
    pub changes: Vec<Change>,
    /// Who is making the change.
    pub author: String,
    /// The description of the change.
    pub message: String,
    /// Free-form annotations; always written, and empty when absent in input.
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

impl CreateChangeset {
    /// Creates a request whose metadata map starts out empty.
    #[must_use]
    pub fn new(
        parents: Vec<ObjectId>,
        changes: Vec<Change>,
        author: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            parents,
            changes,
            author: author.into(),
            message: message.into(),
            metadata: BTreeMap::new(),
        }
    }
}

/// A changeset as stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Changeset {
    /// The changesets this one builds on.
    pub parents: Vec<ObjectId>,
    /// The edits, ordered by path.
    pub changes: Vec<Change>,
    /// Who made the change.
    pub author: String,
    /// The description of the change.
    pub message: String,
    /// When it was recorded, in milliseconds since the Unix epoch.
    pub created_at: u64,
    /// Free-form annotations; required in input.
    pub metadata: BTreeMap<String, String>,
}

impl Changeset {
    /// Turns a request into its stored form, stamped with `created_at`.
    ///
    /// The changes are put in ascending path order; changes with equal paths
    /// keep the order they were given in.
    #[must_use]
    pub fn from_request(request: CreateChangeset, created_at: u64) -> Self {
        let CreateChangeset {
            parents,
            mut changes,
            author,
            message,
            metadata,
        } = request;
        changes.sort_by(|a, b| a.path().cmp(b.path()));
        Self {
            parents,
            changes,
            author,
            message,
            created_at,
            metadata,
        }
    }
}

/// The summary of a stored changeset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ChangesetInfo {
    /// Identifier of the stored changeset.
    pub id: ObjectId,
    /// Sequence number assigned when it was appended to the log.
    pub lsn: u64,
    /// The tree that results from applying it.
    pub root_tree: ObjectId,
}

impl ChangesetInfo {
    /// Builds a summary.
    #[must_use]
    pub fn new(id: ObjectId, lsn: u64, root_tree: ObjectId) -> Self {
        Self { id, lsn, root_tree }
    }
}

/// A changeset together with its summary, flattened into one JSON object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ChangesetRecord {
    /// The summary fields.
    #[serde(flatten)]
    pub info: ChangesetInfo,
    /// The changeset fields.
    #[serde(flatten)]
    pub changeset: Changeset,
}

impl ChangesetRecord {
    /// Pairs a summary with its changeset.
    #[must_use]
    pub fn new(info: ChangesetInfo, changeset: Changeset) -> Self {
        Self { info, changeset }
    }
}

/// One changeset within a [`CreateChain`]; its parent is the item before it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ChainItem {
    /// The edits to apply.
    pub changes: Vec<Change>,
    /// Who is making the change.
    pub author: String,
    /// The description of the change.
    pub message: String,
    /// Free-form annotations; empty when absent in input.
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

impl ChainItem {
    /// Builds an item with no metadata.
    #[must_use]
    pub fn new(
        changes: Vec<Change>,
        author: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            changes,
            author: author.into(),
            message: message.into(),
            metadata: BTreeMap::new(),
        }
    }
}

/// A request to record several changesets in sequence.
///
/// The engine, not this type, enforces that a chain holds between one and
/// 1,000 items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CreateChain {
    /// The parents of the first changeset in the chain.
    pub parents: Vec<ObjectId>,
    /// The changesets, oldest first.
    pub changesets: Vec<ChainItem>,
}

impl CreateChain {
    /// Builds a chain request.
    #[must_use]
    pub fn new(parents: Vec<ObjectId>, changesets: Vec<ChainItem>) -> Self {
        Self {
            parents,
            changesets,
        }
    }
}

/// The reply to a [`CreateChain`]: a summary for each changeset recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ChainCreated {
    /// The summaries, in chain order.
    pub changesets: Vec<ChangesetInfo>,
}

impl ChainCreated {
    /// Builds the reply.
    #[must_use]
    pub fn new(changesets: Vec<ChangesetInfo>) -> Self {
        Self { changesets }
    }
}
