//! Plain data about the changeset log.

use crate::changeset::ChangesetId;

/// Where a changeset sits in a repository's log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogEntry {
    /// Position in the log, starting at 1 and increasing by 1 per changeset.
    pub seq: u64,
    pub id: ChangesetId,
}
