//! Helpers shared by the server's tests.

use graftwood_core::{BlobId, Change, Changeset, ChangesetId, FileMode, RepoId, RepoPath};
use graftwood_store::ChangesetLog;

use crate::{FileEntry, InMemoryServer};

pub fn repo() -> RepoId {
    RepoId::new("server-test").unwrap()
}

pub fn path(text: &str) -> RepoPath {
    RepoPath::new(text).unwrap()
}

/// Create or replace a regular file whose content is `content`. The blob is
/// not uploaded: tree operations only need its ID.
pub fn file(p: &str, content: &str) -> Change {
    Change::Upsert {
        path: path(p),
        blob: BlobId::of(content.as_bytes()),
        mode: FileMode::Regular,
    }
}

pub fn file_with_mode(p: &str, content: &str, mode: FileMode) -> Change {
    Change::Upsert {
        path: path(p),
        blob: BlobId::of(content.as_bytes()),
        mode,
    }
}

pub fn delete(p: &str) -> Change {
    Change::Delete { path: path(p) }
}

/// What a regular file with this content looks like in a listing.
pub fn entry(content: &str) -> FileEntry {
    FileEntry {
        blob: BlobId::of(content.as_bytes()),
        mode: FileMode::Regular,
    }
}

/// Append a changeset straight to the log, skipping the server's validation,
/// and return its ID. `tag` makes otherwise equal changesets distinct.
pub fn commit_raw(
    server: &InMemoryServer,
    parents: &[ChangesetId],
    changes: Vec<Change>,
    tag: &str,
) -> ChangesetId {
    let changeset = Changeset::new(
        parents.to_vec(),
        changes,
        "tester".into(),
        tag.into(),
        1_700_000_000,
    )
    .unwrap();
    server.meta().append(&repo(), &changeset).unwrap().entry.id
}

/// The files at a changeset as `(path, content)` pairs, for readable asserts.
/// Only for files made with [`file`], whose blob IDs map back to nothing, so
/// this compares IDs against the expected contents.
pub fn listing(server: &InMemoryServer, id: &ChangesetId) -> Vec<(String, FileEntry)> {
    server
        .files_at(&repo(), id)
        .unwrap()
        .into_iter()
        .map(|(p, e)| (p.to_string(), e))
        .collect()
}
