//! What planning a commit takes and gives.

use std::collections::BTreeMap;

use graftwood_core::{ChainItem, Change};

use crate::git::authors::AuthorMap;
use crate::git::tree::Skip;

/// How commits are turned into changesets.
#[derive(Debug, Default, Clone)]
pub(crate) struct Options {
    /// How git identities become authors.
    pub(crate) authors: AuthorMap,
    /// When set, only changes at or under this directory are imported.
    pub(crate) prefix: Option<String>,
}

/// One commit, ready to become a changeset.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Planned {
    /// The file changes against the first parent.
    pub(crate) changes: Vec<Change>,
    /// The changeset's author.
    pub(crate) author: String,
    /// The changeset's message, the commit's byte for byte.
    pub(crate) message: String,
    /// The `git.*` provenance keys.
    pub(crate) metadata: BTreeMap<String, String>,
    /// Everything left out, for the summary.
    pub(crate) skips: Vec<Skip>,
}

impl Planned {
    /// Whether the commit changed any file this import carries.
    pub(crate) fn has_changes(&self) -> bool {
        !self.changes.is_empty()
    }

    /// This commit as one item of a chain, or `None` when it changed no file this import
    /// carries.
    pub(crate) fn into_item(self) -> Option<ChainItem> {
        if self.changes.is_empty() {
            return None;
        }
        let mut item = ChainItem::new(self.changes, self.author, self.message);
        item.metadata = self.metadata;
        Some(item)
    }
}
