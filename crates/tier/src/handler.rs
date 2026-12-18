//! Answering object requests for the transport.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use graftwood_access::{Perm, PolicyFile};
use graftwood_core::{BlobId, Changeset, ChangesetId, RepoId, Tree, TreeId};
use graftwood_net::{Handler, Identity};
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
    policy: Option<Arc<PolicyFile>>,
    denied: AtomicU64,
}

impl<R: ObjectReader> ReadHandler<R> {
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            policy: None,
            denied: AtomicU64::new(0),
        }
    }

    /// Serve only callers the policy lets read the whole of a repository
    /// (ADR 0049). A tier holds objects by ID and cannot tell where in the
    /// repository one was found, so it cannot serve a caller with partial
    /// access: that caller is told to read from the server, which can.
    pub fn with_policy(mut self, policy: Arc<PolicyFile>) -> Self {
        self.policy = Some(policy);
        self
    }

    /// How many requests were refused by the policy.
    pub fn denied(&self) -> u64 {
        self.denied.load(Ordering::Relaxed)
    }

    fn permitted(&self, who: &Identity, repo: &RepoId) -> Result<(), WireError> {
        let Some(policy) = &self.policy else {
            return Ok(());
        };
        if policy.current().allows_everywhere(who, repo, Perm::Read) {
            return Ok(());
        }
        self.denied.fetch_add(1, Ordering::Relaxed);
        Err(WireError::new(
            ErrorCode::Forbidden,
            format!(
                "this tier serves only callers who may read all of {repo}, and {who} may not: read from the server"
            ),
        ))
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
    /// A request with no identity is an anonymous one.
    fn handle(&self, request: Request) -> Reply {
        self.handle_as(&Identity::anonymous(), request)
    }

    fn handle_as(&self, who: &Identity, request: Request) -> Reply {
        match &request {
            Request::GetChangeset { repo, .. }
            | Request::GetRootTree { repo, .. }
            | Request::GetTree { repo, .. }
            | Request::GetBlob { repo, .. } => self.permitted(who, repo)?,
            _ => {}
        }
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
        if self.policy.is_some() {
            out.counter(
                "denied_total",
                "Requests refused because the caller may not read all of the repository.",
                self.denied.load(Ordering::Relaxed),
            );
        }
    }
}

impl<R: crate::metrics::Metered> crate::metrics::Metered for std::sync::Arc<R> {
    fn report(&self, out: &mut crate::metrics::Prom) {
        (**self).report(out);
    }
}
