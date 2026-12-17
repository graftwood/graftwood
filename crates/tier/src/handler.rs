//! Answering object requests for the transport.

use graftwood_core::{BlobId, Changeset, ChangesetId, RepoId, Tree, TreeId};
use graftwood_net::Handler;
use graftwood_proto::wire::{ErrorCode, Reply, Request, Response, WireError};

use graftwood_client::ClientError;

/// The reads a tier serves. Answers are the same shape whatever is behind
/// them: found, or `None` for an object that does not exist.
pub trait ObjectReader: Send + Sync + 'static {
    fn changeset(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, ClientError>;
    fn root_tree(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<TreeId>, ClientError>;
    fn tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, ClientError>;
    fn blob_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, ClientError>;
}

/// Serves exactly the object-reading part of the protocol (operations 0 to 4)
/// from an [`ObjectReader`]. Everything else belongs to the server: a tier
/// that forwarded writes would be acting for a client with its own identity,
/// so it refuses them and says where to send them.
pub struct ReadHandler<R> {
    reader: R,
}

impl<R: ObjectReader> ReadHandler<R> {
    pub fn new(reader: R) -> Self {
        Self { reader }
    }

    pub fn reader(&self) -> &R {
        &self.reader
    }
}

/// What a client is told when the tier above fails. Details stay in the log.
fn failure(err: &ClientError) -> WireError {
    if err.is_transient() {
        WireError::new(
            ErrorCode::Unavailable,
            "the tier above is unavailable, try again shortly",
        )
    } else {
        tracing::error!("upstream failure: {err}");
        WireError::new(ErrorCode::Internal, "internal error")
    }
}

impl<R: ObjectReader> Handler for ReadHandler<R> {
    fn handle(&self, request: Request) -> Reply {
        match request {
            Request::Ping => Ok(Response::Pong),
            Request::GetChangeset { repo, id } => self
                .reader
                .changeset(&repo, &id)
                .map(Response::Changeset)
                .map_err(|e| failure(&e)),
            Request::GetRootTree { repo, changeset } => self
                .reader
                .root_tree(&repo, &changeset)
                .map(Response::RootTree)
                .map_err(|e| failure(&e)),
            Request::GetTree { repo, id } => self
                .reader
                .tree(&repo, &id)
                .map(Response::Tree)
                .map_err(|e| failure(&e)),
            Request::GetBlob { repo, id } => self
                .reader
                .blob_frame(&repo, &id)
                .map(Response::Blob)
                .map_err(|e| failure(&e)),
            other => Err(WireError::new(
                ErrorCode::BadRequest,
                format!(
                    "this tier serves only object reads (operation {} is not one): send it to the server",
                    other.opcode()
                ),
            )),
        }
    }
}

/// Every read goes straight to the tier above.
pub struct PassThrough<U>(pub U);

impl<U: crate::Upstream + 'static> ObjectReader for PassThrough<U> {
    fn changeset(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, ClientError> {
        self.0.changeset(repo, id)
    }

    fn root_tree(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<TreeId>, ClientError> {
        self.0.root_tree(repo, changeset)
    }

    fn tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, ClientError> {
        self.0.tree(repo, id)
    }

    fn blob_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, ClientError> {
        self.0.blob_frame(repo, id)
    }
}

impl<R: crate::metrics::Metered> crate::metrics::Metered for ReadHandler<R> {
    fn report(&self, out: &mut crate::metrics::Prom) {
        self.reader.report(out);
    }
}

impl<R: crate::metrics::Metered> crate::metrics::Metered for std::sync::Arc<R> {
    fn report(&self, out: &mut crate::metrics::Prom) {
        (**self).report(out);
    }
}
