//! A blocking client for a graftwood server (task 3.19, `docs/wire.md`).
//!
//! A [`Client`] is one connection. It sends a request and waits for its reply,
//! so it needs no runtime and is easy to use from the CLI and from tests.
//! Code that wants parallelism opens several connections.
//!
//! Blobs are verified here: [`Client::get_blob`] opens the storage frame and
//! checks it against the ID asked for, so a damaged or lying server cannot
//! hand back the wrong content.

pub mod cache;
pub mod config;
pub mod fetch;
pub mod ignore;
pub mod parallel;
pub mod pool;
pub mod textmerge;
pub mod tiers;
pub mod virtualfs;
pub mod workcopy;

use std::fmt;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use graftwood_core::integrity::open_blob_frame;
use graftwood_core::{
    Blob, BlobId, Changeset, ChangesetId, GitOid, RefName, RepoId, RepoPath, Tree, TreeId,
};
use graftwood_proto::wire::{
    ClientHello, FrameError, Request, Response, SUPPORTED_VERSIONS, ServerHello, WireError,
    decode_reply, read_frame, write_frame,
};
use graftwood_proto::*;

pub use graftwood_proto::wire::ErrorCode;

/// What can go wrong talking to a server.
#[derive(Debug)]
pub enum ClientError {
    /// The connection failed or was cut.
    Io(std::io::Error),
    /// The server's bytes were not valid protocol.
    Protocol(String),
    /// The server refused the request or the connection, with a reason.
    Server(WireError),
    /// The server does not have an object it was asked for.
    NotFound(String),
    /// The server closed the connection.
    Closed,
}

impl ClientError {
    /// Whether trying again, on a new connection, could work: the connection
    /// failed or was closed, or the server said it is unavailable. Anything
    /// else (a missing object, bad data, a refused request) will fail the same
    /// way again.
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Io(_) | Self::Closed => true,
            Self::Server(err) => {
                matches!(err.code, ErrorCode::Unavailable | ErrorCode::RateLimited)
            }
            Self::Protocol(_) | Self::NotFound(_) => false,
        }
    }

    /// The server's error code, if the server answered with one.
    pub fn code(&self) -> Option<ErrorCode> {
        match self {
            Self::Server(err) => Some(err.code),
            _ => None,
        }
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "connection error: {err}"),
            Self::Protocol(msg) => write!(f, "protocol error: {msg}"),
            Self::Server(err) => write!(f, "server error: {err}"),
            Self::NotFound(what) => write!(f, "{what}"),
            Self::Closed => write!(f, "the server closed the connection"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<std::io::Error> for ClientError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<FrameError> for ClientError {
    fn from(err: FrameError) -> Self {
        match err {
            FrameError::Io(err) => Self::Io(err),
            other => Self::Protocol(other.to_string()),
        }
    }
}

type Result<T> = std::result::Result<T, ClientError>;

/// Anything a connection can run over.
pub trait Transport: Read + Write + Send {}
impl<T: Read + Write + Send> Transport for T {}

/// One connection to a server.
pub struct Client {
    stream: Box<dyn Transport>,
    next_id: u64,
    max_frame: usize,
    /// The protocol version agreed with the server.
    pub version: u16,
    /// The name the server gave itself.
    pub server: String,
}

/// How to introduce this client.
#[derive(Clone, Debug)]
pub struct Options {
    /// A name for the server's logs.
    pub client_name: String,
    /// Opaque credentials for the server's authenticator.
    pub credentials: Vec<u8>,
    /// Applied to every read and write. `None` waits forever.
    pub timeout: Option<Duration>,
    /// Offer no protocol version above this one. For pinning a client to what
    /// an older server speaks, and for testing compatibility (ADR 0052).
    pub max_version: Option<u16>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            client_name: format!("graftwood-client {}", env!("CARGO_PKG_VERSION")),
            credentials: Vec::new(),
            timeout: Some(Duration::from_secs(60)),
            max_version: None,
        }
    }
}

impl Client {
    /// Connect over TCP.
    pub fn connect_tcp(addr: impl ToSocketAddrs, options: &Options) -> Result<Self> {
        let stream = TcpStream::connect(addr)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(options.timeout)?;
        stream.set_write_timeout(options.timeout)?;
        Self::handshake(Box::new(stream), options)
    }

    /// Connect over TCP and secure the connection with TLS. The server's
    /// certificate must chain to one of `roots_pem` (PEM certificates) and be
    /// valid for `server_name`.
    pub fn connect_tls(
        addr: impl ToSocketAddrs,
        server_name: &str,
        roots_pem: &[u8],
        options: &Options,
    ) -> Result<Self> {
        use rustls::pki_types::{CertificateDer, ServerName, pem::PemObject};
        let mut roots = rustls::RootCertStore::empty();
        for cert in CertificateDer::pem_slice_iter(roots_pem) {
            let cert =
                cert.map_err(|e| ClientError::Protocol(format!("bad root certificate: {e}")))?;
            roots
                .add(cert)
                .map_err(|e| ClientError::Protocol(format!("bad root certificate: {e}")))?;
        }
        if roots.is_empty() {
            return Err(ClientError::Protocol("no root certificates given".into()));
        }
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(|e| ClientError::Protocol(e.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = ServerName::try_from(server_name.to_owned())
            .map_err(|e| ClientError::Protocol(format!("bad server name: {e}")))?;
        let conn = rustls::ClientConnection::new(Arc::new(config), name)
            .map_err(|e| ClientError::Protocol(e.to_string()))?;

        let tcp = TcpStream::connect(addr)?;
        tcp.set_nodelay(true)?;
        tcp.set_read_timeout(options.timeout)?;
        tcp.set_write_timeout(options.timeout)?;
        Self::handshake(Box::new(rustls::StreamOwned::new(conn, tcp)), options)
    }

    /// Connect to a unix socket.
    pub fn connect_unix(path: impl AsRef<Path>, options: &Options) -> Result<Self> {
        let stream = UnixStream::connect(path)?;
        stream.set_read_timeout(options.timeout)?;
        stream.set_write_timeout(options.timeout)?;
        Self::handshake(Box::new(stream), options)
    }

    /// Run the protocol over any stream that is already connected (for
    /// example one wrapped in TLS).
    pub fn handshake(mut stream: Box<dyn Transport>, options: &Options) -> Result<Self> {
        let hello = ClientHello {
            versions: SUPPORTED_VERSIONS
                .iter()
                .copied()
                .filter(|v| options.max_version.is_none_or(|max| *v <= max))
                .collect(),
            client: options.client_name.clone(),
            credentials: options.credentials.clone(),
        };
        write_frame(&mut stream, &hello.encode())?;
        let frame = read_frame(&mut stream, 64 * 1024)?.ok_or(ClientError::Closed)?;
        match ServerHello::decode(&frame)
            .map_err(|err| ClientError::Protocol(format!("bad server hello: {err}")))?
        {
            ServerHello::Rejected(err) => Err(ClientError::Server(err)),
            ServerHello::Accepted {
                version,
                server,
                max_frame,
            } => Ok(Self {
                stream,
                next_id: 1,
                max_frame: usize::try_from(max_frame).unwrap_or(usize::MAX),
                version,
                server,
            }),
        }
    }

    /// Send one request and wait for its reply.
    pub fn call(&mut self, request: Request) -> Result<Response> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = request.encode(id);
        if payload.len() > self.max_frame {
            return Err(ClientError::Protocol(format!(
                "the request is {} bytes and the server accepts at most {}",
                payload.len(),
                self.max_frame
            )));
        }
        write_frame(&mut self.stream, &payload)?;
        let frame = read_frame(&mut self.stream, usize::MAX)?.ok_or(ClientError::Closed)?;
        let (got, reply) = decode_reply(&frame)
            .map_err(|err| ClientError::Protocol(format!("bad reply: {err}")))?;
        // Request id 0 is how a server reports it could not even read ours.
        if got != id && got != 0 {
            return Err(ClientError::Protocol(format!(
                "the reply was for request {got}, not {id}"
            )));
        }
        reply.map_err(ClientError::Server)
    }
}

fn unexpected<T>(what: &str, got: Response) -> Result<T> {
    Err(ClientError::Protocol(format!(
        "expected {what}, got {got:?}"
    )))
}

macro_rules! typed {
    ($(#[$m:meta])* $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty, $req:expr, $pat:pat => $out:expr, $what:literal) => {
        $(#[$m])*
        pub fn $name(&mut self, repo: &RepoId, $($arg: $ty),*) -> Result<$ret> {
            let repo = repo.clone();
            match self.call($req(repo))? {
                $pat => Ok($out),
                other => unexpected($what, other),
            }
        }
    };
}

impl Client {
    /// Check the connection is alive.
    pub fn ping(&mut self) -> Result<()> {
        match self.call(Request::Ping)? {
            Response::Pong => Ok(()),
            other => unexpected("a pong", other),
        }
    }

    typed!(get_changeset(id: &ChangesetId) -> Option<Changeset>,
        |repo| Request::GetChangeset { repo, id: *id }, Response::Changeset(c) => c, "a changeset");
    typed!(get_root_tree(changeset: &ChangesetId) -> Option<TreeId>,
        |repo| Request::GetRootTree { repo, changeset: *changeset }, Response::RootTree(t) => t, "a root tree");
    typed!(get_tree(id: &TreeId) -> Option<Tree>,
        |repo| Request::GetTree { repo, id: *id }, Response::Tree(t) => t, "a tree");
    typed!(missing_blobs(ids: &[BlobId]) -> Vec<BlobId>,
        |repo| Request::MissingBlobs { repo, ids: ids.to_vec() }, Response::Missing(m) => m, "a missing list");
    typed!(create_changeset(new: NewChangeset) -> CreatedChangeset,
        |repo| Request::CreateChangeset { repo, new }, Response::Created(c) => c, "a created changeset");
    typed!(get_ref(name: &RefName) -> Option<ChangesetId>,
        |repo| Request::GetRef { repo, name: name.clone() }, Response::Ref(r) => r, "a ref");
    typed!(list_refs() -> Vec<(RefName, ChangesetId)>,
        |repo| Request::ListRefs { repo }, Response::Refs(r) => r, "refs");
    typed!(move_ref(name: &RefName, expected: Option<ChangesetId>, new: ChangesetId, mode: MoveMode) -> RefMove,
        |repo| Request::MoveRef { repo, name: name.clone(), expected, new, mode }, Response::RefMove(m) => m, "a ref move");
    typed!(delete_ref(name: &RefName, expected: ChangesetId) -> RefMove,
        |repo| Request::DeleteRef { repo, name: name.clone(), expected }, Response::RefMove(m) => m, "a ref move");
    typed!(land(tip: &ChangesetId, target: &RefName) -> LandOutcome,
        |repo| Request::Land { repo, tip: *tip, target: target.clone() }, Response::Land(o) => o, "a land outcome");
    typed!(merge(request: MergeRequest) -> MergeOutcome,
        |repo| Request::Merge { repo, request }, Response::Merge(o) => o, "a merge outcome");
    typed!(rebase(id: &ChangesetId, onto: &ChangesetId) -> RebaseOutcome,
        |repo| Request::Rebase { repo, id: *id, onto: *onto }, Response::Rebase(o) => o, "a rebase outcome");
    typed!(rebase_stack(tip: &ChangesetId, onto: &ChangesetId) -> StackRebase,
        |repo| Request::RebaseStack { repo, tip: *tip, onto: *onto }, Response::RebaseStack(o) => o, "a stack rebase");
    typed!(revert(request: RevertRequest) -> RevertOutcome,
        |repo| Request::Revert { repo, request }, Response::Revert(o) => o, "a revert outcome");
    typed!(history(start: &ChangesetId, mode: HistoryMode, cursor: Option<HistoryCursor>, limit: u64) -> HistoryPage,
        |repo| Request::History { repo, start: *start, mode, cursor, limit }, Response::History(p) => p, "a history page");
    typed!(diff_changesets(from: &ChangesetId, to: &ChangesetId) -> Vec<DiffEntry>,
        |repo| Request::DiffChangesets { repo, from: *from, to: *to }, Response::Diff(d) => d, "a diff");
    typed!(diff_against_merge_base(target: &ChangesetId, tip: &ChangesetId) -> MergeBaseDiff,
        |repo| Request::DiffAgainstMergeBase { repo, target: *target, tip: *tip }, Response::MergeBaseDiff(d) => d, "a merge-base diff");
    typed!(merge_bases(a: &ChangesetId, b: &ChangesetId) -> Vec<ChangesetId>,
        |repo| Request::MergeBases { repo, a: *a, b: *b }, Response::Bases(b) => b, "merge bases");
    typed!(is_ancestor(ancestor: &ChangesetId, descendant: &ChangesetId) -> bool,
        |repo| Request::IsAncestor { repo, ancestor: *ancestor, descendant: *descendant }, Response::Bool(b) => b, "a bool");
    typed!(is_landed(id: &ChangesetId) -> bool,
        |repo| Request::IsLanded { repo, id: *id }, Response::Bool(b) => b, "a bool");
    typed!(list_unlanded(after_seq: u64, limit: u64) -> UnlandedPage,
        |repo| Request::ListUnlanded { repo, after_seq, limit }, Response::Unlanded(p) => p, "an unlanded page");

    /// Fail without sending anything if the server's protocol version is too
    /// old to have an operation.
    fn require_version(&self, what: &str, min: u16) -> Result<()> {
        if self.version >= min {
            Ok(())
        } else {
            Err(ClientError::Protocol(format!(
                "{what} needs protocol version {min}, but the server speaks version {}",
                self.version
            )))
        }
    }

    /// The changeset each git commit became, in the same order, or `None` for
    /// one that was never imported. Needs protocol version 4.
    pub fn changesets_for_git(
        &mut self,
        repo: &RepoId,
        oids: &[GitOid],
    ) -> Result<Vec<Option<ChangesetId>>> {
        self.require_version("the git commit mapping", 4)?;
        match self.call(Request::ChangesetsForGit {
            repo: repo.clone(),
            oids: oids.to_vec(),
        })? {
            Response::ChangesetsForGit(ids) => Ok(ids),
            other => unexpected("a git commit mapping", other),
        }
    }

    /// Every git commit that became each changeset, in the same order, empty
    /// for a changeset that did not come from git. A changeset can have more
    /// than one (an imported commit and each export that wrote it), so callers
    /// pick the object ID that exists in the git repository they mean. Needs
    /// protocol version 4.
    pub fn git_for_changesets(
        &mut self,
        repo: &RepoId,
        changesets: &[ChangesetId],
    ) -> Result<Vec<Vec<GitOid>>> {
        self.require_version("the git commit mapping", 4)?;
        match self.call(Request::GitForChangesets {
            repo: repo.clone(),
            changesets: changesets.to_vec(),
        })? {
            Response::GitForChangesets(oids) => Ok(oids),
            other => unexpected("a git commit mapping", other),
        }
    }

    /// Record that these git commits were imported as these changesets.
    /// Returns how many entries were new. Needs protocol version 4.
    pub fn record_git_commits(
        &mut self,
        repo: &RepoId,
        entries: &[(GitOid, ChangesetId)],
    ) -> Result<u64> {
        self.require_version("the git commit mapping", 4)?;
        match self.call(Request::RecordGitCommits {
            repo: repo.clone(),
            entries: entries.to_vec(),
        })? {
            Response::GitCommitsRecorded(count) => Ok(count),
            other => unexpected("a recorded count", other),
        }
    }

    /// Whether the caller may read every path in the repository. Export asks
    /// before it writes anything, because a partial reader's history and
    /// diffs are filtered (ADR 0075). Needs protocol version 5.
    pub fn can_read_all(&mut self, repo: &RepoId) -> Result<bool> {
        self.require_version("the read-all check", 5)?;
        match self.call(Request::CanReadAll { repo: repo.clone() })? {
            Response::Bool(answer) => Ok(answer),
            other => unexpected("a bool", other),
        }
    }

    /// Changesets on the first-parent line from `start` that touched `path`
    /// (a file, or a directory for anything beneath it), newest first. Needs
    /// protocol version 2.
    pub fn path_history(
        &mut self,
        repo: &RepoId,
        start: &ChangesetId,
        path: &RepoPath,
        cursor: Option<PathHistoryCursor>,
        limit: u64,
    ) -> Result<PathHistoryPage> {
        self.require_version("path history", 2)?;
        let request = Request::PathHistory {
            repo: repo.clone(),
            start: *start,
            path: path.clone(),
            cursor,
            limit,
        };
        match self.call(request)? {
            Response::PathHistory(page) => Ok(page),
            other => unexpected("a path history page", other),
        }
    }

    /// Which changeset introduced each line of the file at `path` as of
    /// `changeset`, or `None` if there is no file there. Needs protocol
    /// version 2.
    pub fn blame(
        &mut self,
        repo: &RepoId,
        changeset: &ChangesetId,
        path: &RepoPath,
    ) -> Result<Option<FileBlame>> {
        self.require_version("blame", 2)?;
        let request = Request::Blame {
            repo: repo.clone(),
            changeset: *changeset,
            path: path.clone(),
        };
        match self.call(request)? {
            Response::Blame(blame) => Ok(blame),
            other => unexpected("blame", other),
        }
    }

    /// Where the files `changeset` added were copied or renamed from. Needs
    /// protocol version 2.
    pub fn copies_in(&mut self, repo: &RepoId, changeset: &ChangesetId) -> Result<Vec<CopyRecord>> {
        self.require_version("copy detection", 2)?;
        match self.call(Request::CopiesIn {
            repo: repo.clone(),
            changeset: *changeset,
        })? {
            Response::Copies(records) => Ok(records),
            other => unexpected("copy records", other),
        }
    }

    /// Files at `changeset` whose paths match a glob (`*`, `?`, `**`; a
    /// pattern with no `/` matches names at any depth). Needs protocol
    /// version 2.
    pub fn search_paths(
        &mut self,
        repo: &RepoId,
        changeset: &ChangesetId,
        pattern: &str,
        case_insensitive: bool,
        cursor: Option<SearchCursor>,
        limit: u64,
    ) -> Result<SearchPage> {
        self.require_version("path search", 2)?;
        let request = Request::SearchPaths {
            repo: repo.clone(),
            changeset: *changeset,
            pattern: pattern.to_owned(),
            case_insensitive,
            cursor,
            limit,
        };
        match self.call(request)? {
            Response::Search(page) => Ok(page),
            other => unexpected("a search page", other),
        }
    }

    /// Ref updates after `after_seq`, waiting up to `wait` for one if there
    /// are none yet.
    pub fn ref_updates(
        &mut self,
        repo: &RepoId,
        after_seq: u64,
        limit: u64,
        wait: Duration,
    ) -> Result<Vec<graftwood_core::RefUpdate>> {
        let wait_millis = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
        let request = Request::RefUpdates {
            repo: repo.clone(),
            after_seq,
            limit,
            wait_millis,
        };
        match self.call(request)? {
            Response::RefUpdates(updates) => Ok(updates),
            other => unexpected("ref updates", other),
        }
    }

    /// Upload a blob. The server checks it hashes to the ID.
    pub fn upload_blob(&mut self, repo: &RepoId, content: &[u8]) -> Result<BlobId> {
        let blob = Blob::new(content.to_vec())
            .map_err(|err| ClientError::Protocol(format!("cannot upload this blob: {err}")))?;
        let frame = graftwood_core::frame::encode(blob.content())
            .map_err(|err| ClientError::Protocol(format!("cannot frame this blob: {err}")))?;
        let id = blob.id();
        match self.call(Request::UploadBlob {
            repo: repo.clone(),
            id,
            frame,
        })? {
            Response::Uploaded => Ok(id),
            other => unexpected("an upload acknowledgement", other),
        }
    }

    /// Upload many blobs and return their IDs, in order. With a server that
    /// speaks protocol version 3 they travel in batches that the server makes
    /// durable together, which is far faster than one at a time, since each
    /// durable write costs a flush of the disk; with an older server they are
    /// sent one by one.
    pub fn upload_blobs(&mut self, repo: &RepoId, contents: &[&[u8]]) -> Result<Vec<BlobId>> {
        /// A batch is sent when it reaches either bound.
        const BATCH_BYTES: usize = 4 << 20;
        const BATCH_BLOBS: usize = 1000;
        if self.version < 3 {
            return contents.iter().map(|c| self.upload_blob(repo, c)).collect();
        }
        let mut ids = Vec::with_capacity(contents.len());
        let mut batch: Vec<(BlobId, Vec<u8>)> = Vec::new();
        let mut bytes = 0usize;
        for content in contents {
            let blob = Blob::new(content.to_vec())
                .map_err(|err| ClientError::Protocol(format!("cannot upload this blob: {err}")))?;
            let frame = graftwood_core::frame::encode(blob.content())
                .map_err(|err| ClientError::Protocol(format!("cannot frame this blob: {err}")))?;
            ids.push(blob.id());
            bytes += frame.len();
            batch.push((blob.id(), frame));
            if bytes >= BATCH_BYTES || batch.len() >= BATCH_BLOBS {
                self.send_batch(repo, std::mem::take(&mut batch))?;
                bytes = 0;
            }
        }
        if !batch.is_empty() {
            self.send_batch(repo, batch)?;
        }
        Ok(ids)
    }

    fn send_batch(&mut self, repo: &RepoId, blobs: Vec<(BlobId, Vec<u8>)>) -> Result<()> {
        match self.call(Request::UploadBlobs {
            repo: repo.clone(),
            blobs,
        })? {
            Response::Uploaded => Ok(()),
            other => unexpected("an upload acknowledgement", other),
        }
    }

    /// Fetch a blob's content. It is checked against `id` before it is
    /// returned.
    pub fn get_blob(&mut self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>> {
        Ok(self
            .get_blob_frame(repo, id)?
            .map(|(_, blob)| blob.into_content()))
    }

    /// Fetch a blob as the storage frame the server sent, with the blob
    /// opened from it. The frame is checked against `id`, and is what a cache
    /// stores.
    pub fn get_blob_frame(
        &mut self,
        repo: &RepoId,
        id: &BlobId,
    ) -> Result<Option<(Vec<u8>, Blob)>> {
        match self.call(Request::GetBlob {
            repo: repo.clone(),
            id: *id,
        })? {
            Response::Blob(None) => Ok(None),
            Response::Blob(Some(frame)) => {
                let blob = open_blob_frame(id, &frame).map_err(|err| {
                    ClientError::Protocol(format!("the server sent a damaged blob: {err}"))
                })?;
                Ok(Some((frame, blob)))
            }
            other => unexpected("a blob", other),
        }
    }

    /// How many requests this connection has sent. Useful to see how much a
    /// piece of work asked of the server.
    pub fn requests_sent(&self) -> u64 {
        self.next_id - 1
    }
}
