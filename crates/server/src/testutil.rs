//! Helpers shared by the server's tests.

use graftwood_core::{BlobId, Change, Changeset, ChangesetId, FileMode, RepoId, RepoPath};
use graftwood_store::{ChangesetLog, GitCommitMap, GitOid};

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

// ---------------------------------------------------------------------------
// Fault injection

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use graftwood_core::{RefName, Tree, TreeId};
use graftwood_store::{
    AncestryIndex, Appended, CasOutcome, DerivedStore, LogEntry, MemoryStore, RefStore, RefUpdate,
    StoreError, TreeStore,
};

/// Take one pending fault from a counter, if there is one.
fn take(counter: &AtomicUsize) -> bool {
    counter
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
        .is_ok()
}

/// A metadata store over a [`MemoryStore`] that fails on demand. Each counter
/// is the number of upcoming calls to fail.
pub struct Faulty {
    pub inner: Arc<MemoryStore>,
    /// Fail `append` before it writes anything.
    pub fail_append_before: AtomicUsize,
    /// Fail `append` after it has committed, so the caller sees an error for a
    /// write that happened (a lost acknowledgement).
    pub fail_append_after: AtomicUsize,
    /// Fail `put_tree`.
    pub fail_put_tree: AtomicUsize,
    /// Fail ref swaps before they write anything.
    pub fail_swap_before: AtomicUsize,
    /// Fail ref swaps after they have committed.
    pub fail_swap_after: AtomicUsize,
    /// Make the next swaps lose: they report a mismatch and write nothing, as
    /// if another writer had moved the ref first.
    pub lose_swaps: AtomicUsize,
    /// Fail writes of derived data whose kind starts with `test-`.
    pub fail_derived_put: AtomicUsize,
}

impl Faulty {
    pub fn new(inner: Arc<MemoryStore>) -> Self {
        Self {
            inner,
            fail_append_before: AtomicUsize::new(0),
            fail_append_after: AtomicUsize::new(0),
            fail_put_tree: AtomicUsize::new(0),
            fail_swap_before: AtomicUsize::new(0),
            fail_swap_after: AtomicUsize::new(0),
            lose_swaps: AtomicUsize::new(0),
            fail_derived_put: AtomicUsize::new(0),
        }
    }
}

/// A server whose metadata store can be made to fail.
pub type FaultyServer = crate::Server<Arc<MemoryStore>, Faulty>;

pub fn faulty_server() -> FaultyServer {
    let store = Arc::new(MemoryStore::new());
    crate::Server::new(Arc::clone(&store), Faulty::new(store))
}

fn injected() -> StoreError {
    StoreError::backend_msg("injected fault")
}

impl ChangesetLog for Faulty {
    fn append(&self, repo: &RepoId, changeset: &Changeset) -> Result<Appended, StoreError> {
        if take(&self.fail_append_before) {
            return Err(injected());
        }
        let appended = self.inner.append(repo, changeset)?;
        if take(&self.fail_append_after) {
            return Err(injected());
        }
        Ok(appended)
    }

    fn get(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, StoreError> {
        ChangesetLog::get(&*self.inner, repo, id)
    }

    fn contains(&self, repo: &RepoId, id: &ChangesetId) -> Result<bool, StoreError> {
        ChangesetLog::contains(&*self.inner, repo, id)
    }

    fn scan(&self, repo: &RepoId, after: u64, limit: usize) -> Result<Vec<LogEntry>, StoreError> {
        self.inner.scan(repo, after, limit)
    }
}

impl AncestryIndex for Faulty {
    fn generation(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<u64>, StoreError> {
        self.inner.generation(repo, id)
    }

    fn parents(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Option<Vec<ChangesetId>>, StoreError> {
        self.inner.parents(repo, id)
    }
}

impl RefStore for Faulty {
    fn get(&self, repo: &RepoId, name: &RefName) -> Result<Option<ChangesetId>, StoreError> {
        RefStore::get(&*self.inner, repo, name)
    }

    fn list(&self, repo: &RepoId) -> Result<Vec<(RefName, ChangesetId)>, StoreError> {
        self.inner.list(repo)
    }

    fn compare_and_swap(
        &self,
        repo: &RepoId,
        name: &RefName,
        expected: Option<ChangesetId>,
        new: Option<ChangesetId>,
    ) -> Result<CasOutcome, StoreError> {
        if take(&self.fail_swap_before) {
            return Err(injected());
        }
        if take(&self.lose_swaps) {
            return Ok(CasOutcome::Mismatch {
                current: RefStore::get(&*self.inner, repo, name)?,
            });
        }
        let outcome = self.inner.compare_and_swap(repo, name, expected, new)?;
        if take(&self.fail_swap_after) {
            return Err(injected());
        }
        Ok(outcome)
    }

    fn ref_updates(
        &self,
        repo: &RepoId,
        after: u64,
        limit: usize,
    ) -> Result<Vec<RefUpdate>, StoreError> {
        self.inner.ref_updates(repo, after, limit)
    }
}

impl DerivedStore for Faulty {
    fn get(
        &self,
        repo: &RepoId,
        kind: &str,
        version: u32,
        id: &ChangesetId,
    ) -> Result<Option<Vec<u8>>, StoreError> {
        DerivedStore::get(&*self.inner, repo, kind, version, id)
    }

    fn put(
        &self,
        repo: &RepoId,
        kind: &str,
        version: u32,
        id: &ChangesetId,
        value: &[u8],
    ) -> Result<(), StoreError> {
        // Only the kinds tests define, not the server's own cached roots.
        if kind.starts_with("test-") && take(&self.fail_derived_put) {
            return Err(injected());
        }
        DerivedStore::put(&*self.inner, repo, kind, version, id, value)
    }
}

impl graftwood_store::PlacementStore for Faulty {
    fn add_placements(
        &self,
        repo: &RepoId,
        placements: &[graftwood_store::Placement],
    ) -> Result<(), StoreError> {
        self.inner.add_placements(repo, placements)
    }

    fn placements(
        &self,
        repo: &RepoId,
        kind: graftwood_store::ObjectKind,
        id: &[u8; 32],
    ) -> Result<Vec<String>, StoreError> {
        self.inner.placements(repo, kind, id)
    }
}

impl GitCommitMap for Faulty {
    fn record_git_commit(
        &self,
        repo: &RepoId,
        git: GitOid,
        changeset: ChangesetId,
    ) -> Result<(), StoreError> {
        self.inner.record_git_commit(repo, git, changeset)
    }

    fn changeset_for_git_commit(
        &self,
        repo: &RepoId,
        git: &GitOid,
    ) -> Result<Option<ChangesetId>, StoreError> {
        self.inner.changeset_for_git_commit(repo, git)
    }

    fn git_commit_for_changeset(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<GitOid>, StoreError> {
        self.inner.git_commit_for_changeset(repo, changeset)
    }

    fn git_commits_for_changeset(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Vec<GitOid>, StoreError> {
        self.inner.git_commits_for_changeset(repo, changeset)
    }

    fn forget_changeset(&self, repo: &RepoId, changeset: &ChangesetId) -> Result<(), StoreError> {
        self.inner.forget_changeset(repo, changeset)
    }

    fn git_mappings(&self, repo: &RepoId) -> Result<Vec<(GitOid, ChangesetId)>, StoreError> {
        self.inner.git_mappings(repo)
    }
}

impl TreeStore for Faulty {
    fn put_tree(&self, repo: &RepoId, tree: &Tree) -> Result<TreeId, StoreError> {
        if take(&self.fail_put_tree) {
            return Err(injected());
        }
        self.inner.put_tree(repo, tree)
    }

    fn get_tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, StoreError> {
        self.inner.get_tree(repo, id)
    }

    fn contains_tree(&self, repo: &RepoId, id: &TreeId) -> Result<bool, StoreError> {
        self.inner.contains_tree(repo, id)
    }
}

// ---------------------------------------------------------------------------
// Creating changesets through the real API

/// Create a changeset the way a client would: upload each file's content, then
/// create the changeset naming the blobs. `files` are created or replaced and
/// `deletes` are removed. `tag` is the message, so it keeps otherwise equal
/// changesets distinct. Panics if the server refuses.
pub fn make<B, M>(
    server: &crate::Server<B, M>,
    parents: &[ChangesetId],
    files: &[(&str, &str)],
    deletes: &[&str],
    tag: &str,
) -> ChangesetId
where
    B: graftwood_store::BlobStore,
    M: graftwood_store::MetaStore,
{
    let mut changes: Vec<Change> = Vec::new();
    for (p, content) in files {
        let blob = server
            .upload_blob(&repo(), content.as_bytes().to_vec())
            .unwrap();
        changes.push(Change::Upsert {
            path: path(p),
            blob,
            mode: FileMode::Regular,
        });
    }
    changes.extend(deletes.iter().map(|p| delete(p)));
    server
        .create_changeset(
            &repo(),
            crate::NewChangeset {
                parents: parents.to_vec(),
                changes,
                author: "tester".into(),
                message: tag.into(),
                timestamp_secs: 1_700_000_000,
            },
        )
        .unwrap_or_else(|err| panic!("creating {tag:?}: {err}"))
        .id
}

/// The files at a changeset as `(path, content)` pairs, reading each blob.
pub fn contents<B, M>(server: &crate::Server<B, M>, id: &ChangesetId) -> Vec<(String, String)>
where
    B: graftwood_store::BlobStore,
    M: graftwood_store::MetaStore,
{
    use graftwood_store::BlobStore;
    server
        .files_at(&repo(), id)
        .unwrap()
        .into_iter()
        .map(|(p, f)| {
            let blob = BlobStore::get(server.blobs(), &repo(), &f.blob)
                .unwrap()
                .expect("blob exists");
            (
                p.to_string(),
                String::from_utf8(blob.content().to_vec()).unwrap(),
            )
        })
        .collect()
}
