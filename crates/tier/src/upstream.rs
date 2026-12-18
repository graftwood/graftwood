//! Asking the tier above.

use std::sync::Arc;
use std::time::Duration;

use graftwood_client::config::ServerAddr;
use graftwood_client::pool::{Pool, RetryPolicy};
use graftwood_client::{Client, ClientError, Options};
use graftwood_core::{BlobId, Changeset, ChangesetId, RepoId, Tree, TreeId};

use crate::role::{Role, check_upstream};

type Result<T> = std::result::Result<T, ClientError>;

/// The four things a tier can ask the tier above for. Everything returned has
/// been checked against the ID asked for, except the root tree of a changeset,
/// which is a fact the tier above computed and nothing in the answer can
/// verify.
pub trait Upstream: Send + Sync {
    fn changeset(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>>;
    fn root_tree(&self, repo: &RepoId, changeset: &ChangesetId) -> Result<Option<TreeId>>;
    fn tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>>;
    /// A blob's storage frame, which opens to the blob `id`.
    fn blob_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>>;
}

impl<U: Upstream + ?Sized> Upstream for Arc<U> {
    fn changeset(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>> {
        (**self).changeset(repo, id)
    }

    fn root_tree(&self, repo: &RepoId, changeset: &ChangesetId) -> Result<Option<TreeId>> {
        (**self).root_tree(repo, changeset)
    }

    fn tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>> {
        (**self).tree(repo, id)
    }

    fn blob_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>> {
        (**self).blob_frame(repo, id)
    }
}

/// Where the upstream is and how to reach it.
#[derive(Clone, Debug)]
pub struct UpstreamConfig {
    /// The tier asking.
    pub role: Role,
    pub addr: ServerAddr,
    /// PEM certificate authorities, for a `tls://` upstream.
    pub ca_pem: Option<Vec<u8>>,
    pub token: Option<String>,
    pub max_connections: usize,
    pub retry: RetryPolicy,
    pub timeout: Duration,
}

type Factory = Box<dyn Fn() -> Result<Client> + Send + Sync>;

/// Upstream connections over the wire protocol, kept in a bounded pool and
/// retried on transient failure. Every new connection is checked to be to the
/// tier above, so a misconfiguration is refused at once and stays refused.
pub struct ClientUpstream {
    pool: Pool<Client, Factory>,
}

impl ClientUpstream {
    /// Connect once to prove the upstream is the right tier, then be ready to
    /// make more connections on demand.
    pub fn connect(config: UpstreamConfig) -> Result<Arc<Self>> {
        let me = config.role;
        let options = Options {
            client_name: me.announcement(),
            credentials: config.token.clone().unwrap_or_default().into_bytes(),
            timeout: Some(config.timeout),
            max_version: None,
        };
        let factory: Factory = Box::new(move || {
            let client = match &config.addr {
                ServerAddr::Tcp(a) => Client::connect_tcp(a.as_str(), &options)?,
                ServerAddr::Unix(p) => Client::connect_unix(p, &options)?,
                ServerAddr::Tls { addr, host } => {
                    let ca = config.ca_pem.as_deref().ok_or_else(|| {
                        ClientError::Protocol("a tls:// upstream needs a CA".into())
                    })?;
                    Client::connect_tls(addr.as_str(), host, ca, &options)?
                }
            };
            check_upstream(me, &client.server).map_err(|e| ClientError::Protocol(e.to_string()))?;
            Ok(client)
        });
        // Prove the upstream is the right tier now if it can be reached. If it
        // cannot be reached yet, start anyway: a tier must come up while the
        // one above is down, serve what it has, and check the first time it
        // does connect. Being the wrong tier is never tolerated.
        match factory() {
            Ok(_probe) => {}
            Err(err) if err.is_transient() => {
                tracing::warn!("the upstream is not reachable yet ({err}); starting anyway");
            }
            Err(err) => return Err(err),
        }
        Ok(Arc::new(Self {
            pool: Pool::new(factory, config.max_connections, config.retry),
        }))
    }

    /// How many connections have been made, for tests and metrics.
    pub fn connections_made(&self) -> u64 {
        self.pool.connections_made()
    }
}

impl Upstream for ClientUpstream {
    fn changeset(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>> {
        let got = self.pool.with_retries(|c| c.get_changeset(repo, id))?;
        match got {
            Some(cs) if cs.id() != *id => Err(ClientError::Protocol(format!(
                "the upstream sent a changeset that is not {id}"
            ))),
            other => Ok(other),
        }
    }

    fn root_tree(&self, repo: &RepoId, changeset: &ChangesetId) -> Result<Option<TreeId>> {
        self.pool.with_retries(|c| c.get_root_tree(repo, changeset))
    }

    fn tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>> {
        let got = self.pool.with_retries(|c| c.get_tree(repo, id))?;
        match got {
            Some(t) if t.id() != *id => Err(ClientError::Protocol(format!(
                "the upstream sent a tree that is not {id}"
            ))),
            other => Ok(other),
        }
    }

    fn blob_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>> {
        Ok(self
            .pool
            .with_retries(|c| c.get_blob_frame(repo, id))?
            .map(|(frame, _)| frame))
    }
}
