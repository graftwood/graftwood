//! Mapping git commit IDs to changesets (ADR 0068).
//!
//! Git names a commit by a SHA-1 or SHA-256 object ID; graftwood names a
//! changeset by a BLAKE3 ID (ADR 0001). Importing history records the
//! correspondence so it can be asked in both directions, which is what makes
//! a re-import idempotent and an incremental export possible.

use graftwood_core::{ChangesetId, RepoId};

pub use graftwood_core::{GitOid, GitOidError};

use crate::StoreError;

/// The git commit that became each changeset, and back (ADR 0068).
///
/// The mapping is per repository and covers SHA-1 and SHA-256 git
/// repositories. Several git commits may map to one changeset, because two
/// commits with identical trees, parents, author, message and timestamp
/// produce the same changeset; the reverse lookup then returns one of them,
/// picked deterministically by object ID.
pub trait GitCommitMap: Send + Sync {
    /// Record that `git` was imported as `changeset`.
    ///
    /// Recording the same pair again is a no-op. Recording a different
    /// changeset for an object ID that already has one fails with
    /// [`StoreError::GitMappingConflict`], because overwriting it would make an
    /// incremental import silently map one commit to two histories.
    fn record_git_commit(
        &self,
        repo: &RepoId,
        git: GitOid,
        changeset: ChangesetId,
    ) -> Result<(), StoreError>;

    /// The changeset a git commit became, if it was imported.
    fn changeset_for_git_commit(
        &self,
        repo: &RepoId,
        git: &GitOid,
    ) -> Result<Option<ChangesetId>, StoreError>;

    /// One git commit that became this changeset, if it came from git.
    fn git_commit_for_changeset(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<GitOid>, StoreError>;

    /// Every git commit mapped to this changeset, ordered by object ID.
    ///
    /// A changeset can have more than one: an imported commit has the source
    /// object ID, and each export that wrote it records its own. Callers that
    /// need the object ID in a particular git repository pick the one that
    /// exists there.
    fn git_commits_for_changeset(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Vec<GitOid>, StoreError>;

    /// Remove every mapping that points at `changeset`, for example when
    /// garbage collection removes it.
    fn forget_changeset(&self, repo: &RepoId, changeset: &ChangesetId) -> Result<(), StoreError>;

    /// Every mapping in the repository, ordered by git object ID, for the
    /// integrity checker.
    fn git_mappings(&self, repo: &RepoId) -> Result<Vec<(GitOid, ChangesetId)>, StoreError>;
}
