//! Limits a deployment places on requests.

use std::time::Duration;

use graftwood_core::MAX_BLOB_SIZE;

/// Caps that keep one request from using unbounded memory or time. The
/// defaults are generous. A deployment may lower them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Largest blob accepted, in bytes. Never more than [`MAX_BLOB_SIZE`]
    /// (ADR 0010).
    pub max_blob_bytes: u64,
    /// Most blobs in one upload-many request.
    pub max_upload_batch_blobs: usize,
    /// Most bytes of frames in one upload-many request. A client sends bigger
    /// sets in several requests.
    pub max_upload_batch_bytes: usize,
    /// Most blob IDs in one "which of these are missing" query.
    pub max_ids_per_query: usize,
    /// Most changes in one changeset.
    pub max_changes_per_changeset: usize,
    /// Longest changeset message, in bytes.
    pub max_message_bytes: usize,
    /// Longest author string, in bytes.
    pub max_author_bytes: usize,
    /// Most parents of one changeset.
    pub max_parents: usize,
    /// Most changesets returned in one page of history.
    pub max_history_page: usize,
    /// Most ref updates returned in one call.
    pub max_ref_updates_page: usize,
    /// Longest a call may wait for a ref to move.
    pub max_wait: Duration,
    /// Most log entries one call to list unlanded changesets looks at.
    pub max_unlanded_scan: usize,
    /// Most changesets one derived-data request may compute. A longer
    /// uncomputed history is filled in by repeated calls, oldest first, which
    /// is what backfilling does (task 4.2).
    pub max_derive_steps: usize,
    /// Most changesets one path-history call examines. A call that reaches it
    /// returns what it found with a cursor to continue from.
    pub max_path_scan: usize,
    /// Most tree entries one path search visits. A call that reaches it
    /// returns what it found with a cursor to continue from.
    pub max_search_scan: usize,
    /// How many times one landing starts over after losing a race for the ref
    /// before it gives up and says so. Every lost race means another landing
    /// won, so the system as a whole always makes progress; this only bounds
    /// how long one caller waits. It should exceed the number of landings that
    /// can be racing at once (ADR 0051).
    pub max_land_attempts: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_blob_bytes: MAX_BLOB_SIZE,
            max_upload_batch_blobs: 10_000,
            max_upload_batch_bytes: 64 << 20,
            max_ids_per_query: 100_000,
            max_changes_per_changeset: 100_000,
            max_message_bytes: 1 << 20,
            max_author_bytes: 1024,
            max_parents: 16,
            max_history_page: 1000,
            max_ref_updates_page: 1000,
            max_wait: Duration::from_secs(60),
            max_unlanded_scan: 10_000,
            max_derive_steps: 100_000,
            max_path_scan: 100_000,
            max_search_scan: 200_000,
            max_land_attempts: 64,
        }
    }
}

impl Limits {
    /// These limits with every value brought inside what the format allows.
    pub(crate) fn clamped(mut self) -> Self {
        self.max_blob_bytes = self.max_blob_bytes.min(MAX_BLOB_SIZE);
        self.max_land_attempts = self.max_land_attempts.max(1);
        self
    }
}
