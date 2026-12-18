//! Sharing a store, and the combined metadata store.

use std::sync::Arc;

use graftwood_core::{Blob, BlobId, Changeset, ChangesetId, RefName, RepoId, Tree, TreeId};

use crate::{
    AncestryIndex, Appended, BlobStore, CasOutcome, ChangesetLog, DerivedStore, GitCommitMap,
    GitOid, LogEntry, RefStore, RefUpdate, StoreError, TreeStore,
};
use crate::{ObjectKind, Placement, PlacementStore};

/// Everything except blob content: the changeset log, ancestry index, refs,
/// derived data, trees, placements and the git-commit mapping. SQLite and the
/// in-memory store provide all of it.
pub trait MetaStore:
    ChangesetLog + AncestryIndex + RefStore + DerivedStore + TreeStore + PlacementStore + GitCommitMap
{
}

impl<T> MetaStore for T where
    T: ChangesetLog
        + AncestryIndex
        + RefStore
        + DerivedStore
        + TreeStore
        + PlacementStore
        + GitCommitMap
{
}

// A store behind an `Arc` is a store, so one instance can serve several roles
// (for example `MemoryStore` as both blob and metadata store) or be shared
// between threads.

impl<T: BlobStore + ?Sized> BlobStore for Arc<T> {
    fn put_frame(&self, repo: &RepoId, id: &BlobId, frame: &[u8]) -> Result<(), StoreError> {
        (**self).put_frame(repo, id, frame)
    }

    fn put_frames(&self, repo: &RepoId, frames: &[(BlobId, Vec<u8>)]) -> Result<(), StoreError> {
        (**self).put_frames(repo, frames)
    }

    fn get_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, StoreError> {
        (**self).get_frame(repo, id)
    }

    fn contains(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError> {
        BlobStore::contains(&**self, repo, id)
    }

    fn put(&self, repo: &RepoId, blob: &Blob) -> Result<BlobId, StoreError> {
        (**self).put(repo, blob)
    }

    fn can_sweep(&self) -> bool {
        (**self).can_sweep()
    }

    fn touch(&self, repo: &RepoId, id: &BlobId) -> Result<(), StoreError> {
        (**self).touch(repo, id)
    }

    fn list_blobs(
        &self,
        repo: &RepoId,
        after: Option<&BlobId>,
        limit: usize,
    ) -> Result<Vec<crate::BlobEntry>, StoreError> {
        (**self).list_blobs(repo, after, limit)
    }

    fn delete_blob(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError> {
        (**self).delete_blob(repo, id)
    }

    fn get(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Blob>, StoreError> {
        BlobStore::get(&**self, repo, id)
    }
}

impl<T: ChangesetLog + ?Sized> ChangesetLog for Arc<T> {
    fn append(&self, repo: &RepoId, changeset: &Changeset) -> Result<Appended, StoreError> {
        (**self).append(repo, changeset)
    }

    fn get(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, StoreError> {
        ChangesetLog::get(&**self, repo, id)
    }

    fn contains(&self, repo: &RepoId, id: &ChangesetId) -> Result<bool, StoreError> {
        ChangesetLog::contains(&**self, repo, id)
    }

    fn scan(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<LogEntry>, StoreError> {
        (**self).scan(repo, after_seq, limit)
    }
}

impl<T: AncestryIndex + ?Sized> AncestryIndex for Arc<T> {
    fn generation(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<u64>, StoreError> {
        (**self).generation(repo, id)
    }

    fn parents(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Option<Vec<ChangesetId>>, StoreError> {
        (**self).parents(repo, id)
    }
}

impl<T: RefStore + ?Sized> RefStore for Arc<T> {
    fn get(&self, repo: &RepoId, name: &RefName) -> Result<Option<ChangesetId>, StoreError> {
        RefStore::get(&**self, repo, name)
    }

    fn list(&self, repo: &RepoId) -> Result<Vec<(RefName, ChangesetId)>, StoreError> {
        (**self).list(repo)
    }

    fn compare_and_swap(
        &self,
        repo: &RepoId,
        name: &RefName,
        expected: Option<ChangesetId>,
        new: Option<ChangesetId>,
    ) -> Result<CasOutcome, StoreError> {
        (**self).compare_and_swap(repo, name, expected, new)
    }

    fn ref_updates(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<RefUpdate>, StoreError> {
        (**self).ref_updates(repo, after_seq, limit)
    }
}

impl<T: DerivedStore + ?Sized> DerivedStore for Arc<T> {
    fn get(
        &self,
        repo: &RepoId,
        kind: &str,
        version: u32,
        id: &ChangesetId,
    ) -> Result<Option<Vec<u8>>, StoreError> {
        DerivedStore::get(&**self, repo, kind, version, id)
    }

    fn put(
        &self,
        repo: &RepoId,
        kind: &str,
        version: u32,
        id: &ChangesetId,
        value: &[u8],
    ) -> Result<(), StoreError> {
        DerivedStore::put(&**self, repo, kind, version, id, value)
    }
}

impl<T: TreeStore + ?Sized> TreeStore for Arc<T> {
    fn put_tree(&self, repo: &RepoId, tree: &Tree) -> Result<TreeId, StoreError> {
        (**self).put_tree(repo, tree)
    }

    fn get_tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, StoreError> {
        (**self).get_tree(repo, id)
    }

    fn contains_tree(&self, repo: &RepoId, id: &TreeId) -> Result<bool, StoreError> {
        (**self).contains_tree(repo, id)
    }
}

impl<T: PlacementStore + ?Sized> PlacementStore for Arc<T> {
    fn add_placements(&self, repo: &RepoId, placements: &[Placement]) -> Result<(), StoreError> {
        (**self).add_placements(repo, placements)
    }

    fn placements(
        &self,
        repo: &RepoId,
        kind: ObjectKind,
        id: &[u8; 32],
    ) -> Result<Vec<String>, StoreError> {
        (**self).placements(repo, kind, id)
    }
}

impl<T: GitCommitMap + ?Sized> GitCommitMap for Arc<T> {
    fn record_git_commit(
        &self,
        repo: &RepoId,
        git: GitOid,
        changeset: ChangesetId,
    ) -> Result<(), StoreError> {
        (**self).record_git_commit(repo, git, changeset)
    }

    fn changeset_for_git_commit(
        &self,
        repo: &RepoId,
        git: &GitOid,
    ) -> Result<Option<ChangesetId>, StoreError> {
        (**self).changeset_for_git_commit(repo, git)
    }

    fn git_commit_for_changeset(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<GitOid>, StoreError> {
        (**self).git_commit_for_changeset(repo, changeset)
    }

    fn git_commits_for_changeset(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Vec<GitOid>, StoreError> {
        (**self).git_commits_for_changeset(repo, changeset)
    }

    fn forget_changeset(&self, repo: &RepoId, changeset: &ChangesetId) -> Result<(), StoreError> {
        (**self).forget_changeset(repo, changeset)
    }

    fn git_mappings(&self, repo: &RepoId) -> Result<Vec<(GitOid, ChangesetId)>, StoreError> {
        (**self).git_mappings(repo)
    }
}
