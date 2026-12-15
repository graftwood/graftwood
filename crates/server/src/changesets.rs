//! Looking up changesets.

use graftwood_core::{Changeset, ChangesetId, RepoId};
use graftwood_store::{BlobStore, ChangesetLog, MetaStore};

use crate::{Server, ServerError};

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// A changeset that must exist.
    pub(crate) fn changeset(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Changeset, ServerError> {
        ChangesetLog::get(self.meta(), repo, id)?.ok_or(ServerError::MissingChangeset(*id))
    }

    /// A changeset, or `None` if there is none with that ID.
    pub fn find_changeset(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Option<Changeset>, ServerError> {
        Ok(ChangesetLog::get(self.meta(), repo, id)?)
    }
}
