//! A blocking HTTP client for the Graftwood server API.
//!
//! Each method maps to one endpoint and returns the decoded protocol payload.
//! The client checks the protocol version on [`ServerClient::info`], so a
//! caller that starts there never talks to a server it cannot understand.
//!
//! Query methods return one page at a time and leave following `next` to
//! the caller. Repository paths in a URL are percent-encoded here, and
//! query-string values by the HTTP client, so a file named `a b#c?.txt`
//! reaches the server intact.
//!
//! One client holds one connection pool, so the many requests of a clone or
//! an import reuse connections instead of opening one each.

use std::path::{Path, PathBuf};
use std::time::Duration;

use graftwood_core::{
    BlameResponse, ChainCreated, ChangesRequest, ChangesResponse, ChangesetInfo, ChangesetRecord,
    CreateChain, CreateChangeset, DaemonInfo, DiffPage, DiffRequest, ErrorBody, FetchObjects,
    IsAncestorResponse, LandRequest, LandResponse, ListRefs, ListTreeRequest, LogPage, LogRequest,
    MAX_FETCH_OBJECTS, MergeBaseResponse, ObjectId, RebaseRequest, RebaseResponse, RefPage,
    RefValue, RepoPath, RevertRequest, ServerInfo, StatEntry, StoredObjects, Token, TreePage,
    UpdateRef, WatchRequest, WatchResponse, WhoAmI, is_compatible,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use ureq::Body;
use ureq::http::Response;

use crate::{Error, Result};

/// An upstream answer relayed without being decoded: what a daemon passes
/// back to its own client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forwarded {
    /// The HTTP status the server answered.
    pub status: u16,
    /// The `content-type` header, when there was one.
    pub content_type: Option<String>,
    /// The body, byte for byte.
    pub body: Vec<u8>,
}

/// How a client that goes through a daemon retries a daemon that answers
/// `Unavailable`: how many times it asks in all, and how long it waits before
/// the second, doubling each time up to [`MAX_DELAY`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Backoff {
    pub(crate) attempts: u32,
    pub(crate) first_delay: Duration,
}

/// The longest wait between two attempts.
const MAX_DELAY: Duration = Duration::from_secs(2);

impl Backoff {
    /// What `gw` uses: eight attempts over about five seconds.
    pub(crate) const DEFAULT: Self = Self {
        attempts: 8,
        first_delay: Duration::from_millis(50),
    };
}

/// A credential that does not print: `{:?}` of a client must never show a token.
#[derive(Clone)]
struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// A client for one Graftwood server.
#[derive(Debug, Clone)]
pub struct ServerClient {
    base: String,
    /// What requests are addressed to: `base`, or a placeholder host for a socket.
    origin: String,
    agent: ureq::Agent,
    /// The retry policy for `Unavailable`, from a busy daemon, cache, or server.
    retry: Backoff,
    /// Whether requests go through a daemon.
    daemon: bool,
    /// Why every request must be refused, when the URL or the CA file is
    /// unusable: reported by the first request, so building a client never fails.
    refusal: Option<Refusal>,
    /// Working copies with fewer tracked files than this are scanned, not
    /// looked up in the daemon's journal.
    journal_floor: usize,
    /// The `Authorization` header value to send, when the server requires a token.
    authorization: Option<Secret>,
}

impl ServerClient {
    /// Creates a client for the server at `base`, such as
    /// `http://127.0.0.1:7878`. A trailing `/` is ignored.
    ///
    /// # Examples
    ///
    /// ```
    /// # use graftwood::ServerClient;
    /// let client = ServerClient::new("http://127.0.0.1:7878/");
    /// assert_eq!(client.base(), "http://127.0.0.1:7878");
    /// ```
    #[must_use]
    pub fn new(base: impl Into<String>) -> Self {
        let mut base = base.into();
        while base.ends_with('/') {
            base.pop();
        }
        // A server on a Unix socket is named `unix:/path`; its requests go over the
        // socket, and the host they carry is a placeholder.
        let (agent, origin) = match base.strip_prefix("unix:") {
            Some(path) => (
                crate::link::unix_agent(PathBuf::from(path)),
                "http://localhost".to_owned(),
            ),
            None => (
                ureq::Agent::config_builder()
                    .http_status_as_error(false)
                    .build()
                    .into(),
                base.clone(),
            ),
        };
        Self {
            base,
            origin,
            agent,
            retry: Backoff::DEFAULT,
            daemon: false,
            refusal: None,
            journal_floor: 0,
            authorization: None,
        }
    }

    /// Creates a client for the server at `base` whose requests go to the
    /// daemon listening on `socket`, which relays them. `base` is still the
    /// server's address, for display and for the working copies that remember
    /// it. A daemon that answers `Unavailable` is asked again, with `backoff`,
    /// and never bypassed.
    pub(crate) fn through(
        base: impl Into<String>,
        socket: &Path,
        backoff: Backoff,
        journal_floor: usize,
    ) -> Self {
        let mut client = Self::new(base);
        client.agent = crate::link::unix_agent(socket.to_path_buf());
        // The daemon holds the server's address, path prefix included, and adds it to what it
        // forwards, so a request to it is addressed from the root. A host is only a placeholder.
        "http://localhost".clone_into(&mut client.origin);
        client.retry = backoff;
        client.daemon = true;
        client.journal_floor = journal_floor;
        client
    }

    /// The same client, with the transport rules in `tls` applied: a CA file
    /// that replaces the built-in roots for this connection, and a refusal of
    /// plain `http://` to a host that is not this machine.
    #[must_use]
    pub fn with_tls(mut self, tls: &Tls) -> Self {
        if self.base.starts_with("http://") && !tls.allow_insecure_http && !is_loopback(&self.base)
        {
            self.refusal = Some(Refusal::Insecure(self.base.clone()));
        }
        if let Some(path) = &tls.ca_file
            && !self.daemon
        {
            match agent_trusting(path) {
                Ok(agent) => self.agent = agent,
                Err(message) => self.refusal = Some(Refusal::CaFile(path.clone(), message)),
            }
        }
        self
    }

    /// The same client, sending `token` as a bearer token with every request.
    #[must_use]
    pub fn with_token(mut self, token: &str) -> Self {
        self.authorization = Some(Secret(format!("Bearer {token}")));
        self
    }

    /// The same client, sending `value` as the `Authorization` header of every request: how a
    /// daemon passes on the credential of the client it serves.
    #[must_use]
    pub fn with_authorization(mut self, value: &str) -> Self {
        self.authorization = Some(Secret(value.to_owned()));
        self
    }

    /// The same client, sending the token stored for its server's origin, or `GRAFTWOOD_TOKEN`
    /// when the server was named with `--server` or `GRAFTWOOD_SERVER` (`named`). A credentials file
    /// that cannot be used refuses every request, so a token is never silently left off.
    #[must_use]
    pub(crate) fn with_credentials(mut self, named: bool) -> Self {
        match crate::credentials::token_for(&self.base, named) {
            Ok(Some(token)) => self = self.with_token(&token),
            Err(Error::Credentials { path, message }) => {
                self.refusal = Some(Refusal::Credentials(path, message));
            }
            Ok(None) | Err(_) => {}
        }
        self
    }

    /// Asks the server who the token this client sends is, and what it may do, with
    /// `GET /v1/whoami`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`]; a token the server does not accept is
    /// [`Error::Server`] with code `Unauthenticated`.
    pub fn whoami(&self) -> Result<WhoAmI> {
        let url = self.url("/v1/whoami");
        self.retrying(|| json(&url, self.get(&url).call()))
    }

    /// A `GET` to `url`, with the credential when there is one.
    fn get(&self, url: &str) -> ureq::RequestBuilder<ureq::typestate::WithoutBody> {
        let request = self.agent.get(url);
        match &self.authorization {
            Some(value) => request.header("authorization", &value.0),
            None => request,
        }
    }

    /// A `POST` to `url`, with the credential when there is one.
    fn post(&self, url: &str) -> ureq::RequestBuilder<ureq::typestate::WithBody> {
        let request = self.agent.post(url);
        match &self.authorization {
            Some(value) => request.header("authorization", &value.0),
            None => request,
        }
    }

    /// The fewest tracked files for which the daemon's journal is consulted.
    pub(crate) fn journal_floor(&self) -> usize {
        self.journal_floor
    }

    /// Whether requests go through a daemon.
    #[must_use]
    pub fn is_through_daemon(&self) -> bool {
        self.daemon
    }

    /// The server's base URL, without a trailing `/`.
    #[must_use]
    pub fn base(&self) -> &str {
        &self.base
    }

    /// Fetches `GET /v1/version` and checks that the protocol binds.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Request`] when the server cannot be reached or answers
    /// with an error status, [`Error::Decode`] when the body is not a
    /// [`ServerInfo`], and [`Error::IncompatibleProtocol`] when the server's
    /// protocol version does not bind to this client's.
    pub fn info(&self) -> Result<ServerInfo> {
        let url = self.url("/v1/version");
        let info: ServerInfo = self.retrying(|| json(&url, self.get(&url).call()))?;
        if !is_compatible(info.protocol_version) {
            return Err(Error::IncompatibleProtocol {
                server: info.protocol_version,
            });
        }
        Ok(info)
    }

    /// Relays `GET path_and_query` and returns the answer as it came, whatever
    /// its status. A node daemon uses it to pass requests it does not answer
    /// itself.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Request`] when the server cannot be reached or its
    /// answer cannot be read.
    pub fn forward_get(&self, path_and_query: &str) -> Result<Forwarded> {
        let url = self.url(path_and_query);
        self.retrying(|| relayed(&url, self.get(&url).call()))
    }

    /// Relays `POST path_and_query` with `body`, and returns the answer as it
    /// came, whatever its status.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::forward_get`].
    pub fn forward_post(
        &self,
        path_and_query: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Result<Forwarded> {
        let url = self.url(path_and_query);
        self.retrying(|| {
            let mut request = self.post(&url);
            if let Some(content_type) = content_type {
                request = request.header("content-type", content_type);
            }
            relayed(&url, request.send(body))
        })
    }

    /// Asks a daemon what it is with `GET /v1/daemon`. A server answers
    /// `NotFound`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Request`] when nothing answers, [`Error::Server`] when
    /// what answers is not a daemon, and [`Error::Decode`] when its answer is
    /// not a [`DaemonInfo`].
    pub(crate) fn daemon_info(&self) -> Result<DaemonInfo> {
        let url = self.url("/v1/daemon");
        self.retrying(|| json(&url, self.get(&url).call()))
    }

    /// Asks the daemon to watch the working copy at `root` and returns a point
    /// in its change journal, with `POST /v1/daemon/watch`. Asking again for a
    /// root already watched changes nothing.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::daemon_info`]; a server answers `NotFound`.
    pub(crate) fn watch(&self, root: &str) -> Result<Token> {
        let response: WatchResponse =
            self.post_json("/v1/daemon/watch", &WatchRequest::new(root))?;
        Ok(response.token)
    }

    /// Asks the daemon what changed in the working copy at `root` since
    /// `since`, with `POST /v1/daemon/changes`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::daemon_info`].
    pub(crate) fn changes(&self, root: &str, since: &Token) -> Result<ChangesResponse> {
        self.post_json(
            "/v1/daemon/changes",
            &ChangesRequest::new(root, since.clone()),
        )
    }

    /// Uploads a frame stream of blobs with `POST /v1/blobs`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Request`] when the server cannot be reached,
    /// [`Error::Server`] when it rejects the upload, and [`Error::Decode`]
    /// when its answer is not a [`StoredObjects`].
    pub fn upload_blobs(&self, frames: &[u8]) -> Result<StoredObjects> {
        let url = self.url("/v1/blobs");
        self.retrying(|| {
            let request = self
                .post(&url)
                .header("content-type", "application/octet-stream");
            json(&url, request.send(frames))
        })
    }

    /// Fetches trees and blobs by id with `POST /v1/objects`, returning the
    /// raw frame stream in request order.
    ///
    /// The server bounds each answer ([`MAX_FETCH_OBJECTS`] ids, and about
    /// [`graftwood_core::MAX_FETCH_BYTES`]), so this asks for at most
    /// [`MAX_FETCH_OBJECTS`] at a time and splits any request the server
    /// refuses with `LimitExceeded` until each part is answered. A single
    /// object is always answered.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`].
    pub fn fetch_objects(&self, ids: &[ObjectId]) -> Result<Vec<u8>> {
        let url = self.url("/v1/objects");
        fetch_split(ids, &mut |part| {
            let request = FetchObjects::new(part.to_vec());
            self.retrying(|| bytes(&url, self.post(&url).send_json(&request)))
        })
    }

    /// Creates a changeset with `POST /v1/changesets`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`].
    pub fn create_changeset(&self, request: &CreateChangeset) -> Result<ChangesetInfo> {
        self.post_write("/v1/changesets", request)
    }

    /// Creates a linear run of changesets, each the child of the one before, with
    /// `POST /v1/changesets/chain`: one request and one durable flush. Like
    /// [`ServerClient::create_changeset`] it is repeated only when a tier says it did not
    /// process it.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`]; a failing item is [`Error::Server`] with that
    /// item's own code and a message starting `changeset <n> of the chain`, and the items
    /// before it were created.
    pub fn create_chain(&self, request: &CreateChain) -> Result<ChainCreated> {
        self.post_write("/v1/changesets/chain", request)
    }

    /// Reads a changeset with `GET /v1/changesets/{id}`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`].
    pub fn changeset(&self, id: ObjectId) -> Result<ChangesetRecord> {
        let url = self.url(&format!("/v1/changesets/{id}"));
        self.retrying(|| json(&url, self.get(&url).call()))
    }

    /// Reads a ref with `GET /v1/refs/{name}`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`]; a missing ref is
    /// [`Error::Server`] with code `NotFound`.
    pub fn get_ref(&self, name: &str) -> Result<RefValue> {
        let url = self.url(&format!("/v1/refs/{name}"));
        self.retrying(|| json(&url, self.get(&url).call()))
    }

    /// One page of refs in name order with `GET /v1/refs`. A server holding more refs
    /// than a page answers with a `next` to pass as `after`; [`ServerClient::all_refs`]
    /// follows it.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`]; a cursor outside the prefix, or a limit
    /// of zero, is [`Error::Server`] with code `InvalidArgument`.
    pub fn list_refs(&self, request: &ListRefs) -> Result<RefPage> {
        let url = self.url("/v1/refs");
        self.retrying(|| {
            let mut call = self.get(&url);
            if let Some(prefix) = &request.prefix {
                call = call.query("prefix", prefix);
            }
            if let Some(limit) = request.limit {
                call = call.query("limit", limit.to_string());
            }
            if let Some(after) = &request.after {
                call = call.query("after", after);
            }
            json(&url, call.call())
        })
    }

    /// Every ref under `prefix` (every ref for `None`), following each page's `next` to
    /// the end. Refs are few by design, but the server bounds each page, so a caller that
    /// wants all of them must not stop at the first.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::list_refs`]; the refs read before a failure are dropped.
    pub fn all_refs(&self, prefix: Option<&str>) -> Result<Vec<RefValue>> {
        let mut request = ListRefs::new();
        request.prefix = prefix.map(str::to_owned);
        let mut refs = Vec::new();
        loop {
            let page = self.list_refs(&request)?;
            refs.extend(page.refs);
            match page.next {
                Some(next) => request.after = Some(next),
                None => return Ok(refs),
            }
        }
    }

    /// Moves a ref by compare-and-swap with `POST /v1/refs/{name}`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`]; a lost swap is
    /// [`Error::Server`] with code `RefConflict`.
    pub fn update_ref(&self, name: &str, update: UpdateRef) -> Result<RefValue> {
        self.post_write(&format!("/v1/refs/{name}"), &update)
    }

    /// Reads a page of first-parent history with `GET /v1/log`: by range,
    /// or only the changesets that changed `request.path` when it is set.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`]; an `until` off `from`'s
    /// first-parent line is [`Error::Server`] with code
    /// `NotOnFirstParentLine`.
    pub fn log(&self, request: &LogRequest) -> Result<LogPage> {
        let url = self.url("/v1/log");
        self.retrying(|| {
            let mut call = self.get(&url).query("from", request.from.to_string());
            if let Some(until) = request.until {
                call = call.query("until", until.to_string());
            }
            if let Some(path) = &request.path {
                call = call.query("path", path.as_str());
            }
            if let Some(limit) = request.limit {
                call = call.query("limit", limit.to_string());
            }
            json(&url, call.call())
        })
    }

    /// Asks whether `ancestor` is an ancestor of `descendant` with
    /// `GET /v1/ancestry/is-ancestor`. A changeset is its own ancestor.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`].
    pub fn is_ancestor(
        &self,
        ancestor: ObjectId,
        descendant: ObjectId,
    ) -> Result<IsAncestorResponse> {
        let url = self.url("/v1/ancestry/is-ancestor");
        self.retrying(|| {
            let call = self
                .get(&url)
                .query("ancestor", ancestor.to_string())
                .query("descendant", descendant.to_string());
            json(&url, call.call())
        })
    }

    /// Finds the best common ancestor of `a` and `b` with
    /// `GET /v1/ancestry/merge-base`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`].
    pub fn merge_base(&self, a: ObjectId, b: ObjectId) -> Result<MergeBaseResponse> {
        let url = self.url("/v1/ancestry/merge-base");
        self.retrying(|| {
            let call = self
                .get(&url)
                .query("a", a.to_string())
                .query("b", b.to_string());
            json(&url, call.call())
        })
    }

    /// Reads a page of the changes between two snapshots with
    /// `POST /v1/diff`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`].
    pub fn diff(&self, request: &DiffRequest) -> Result<DiffPage> {
        self.post_json("/v1/diff", request)
    }

    /// Reads what lives at `path` in a changeset's snapshot with
    /// `GET /v1/changesets/{id}/stat/{path}`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`]; nothing at the path is
    /// [`Error::Server`] with code `NotFound`.
    pub fn stat(&self, changeset: ObjectId, path: &RepoPath) -> Result<StatEntry> {
        let url = self.url(&format!(
            "/v1/changesets/{changeset}/stat/{}",
            encode_path(path)
        ));
        self.retrying(|| json(&url, self.get(&url).call()))
    }

    /// Reads a page of a directory listing with
    /// `GET /v1/changesets/{id}/tree[/{path}]`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`]; a path that is not a
    /// directory is [`Error::Server`] with code `NotFound`.
    pub fn list_tree(&self, request: &ListTreeRequest) -> Result<TreePage> {
        let url = match &request.path {
            None => self.url(&format!("/v1/changesets/{}/tree", request.changeset)),
            Some(path) => self.url(&format!(
                "/v1/changesets/{}/tree/{}",
                request.changeset,
                encode_path(path)
            )),
        };
        self.retrying(|| {
            let mut call = self.get(&url);
            if request.recursive {
                call = call.query("recursive", "true");
            }
            if let Some(limit) = request.limit {
                call = call.query("limit", limit.to_string());
            }
            if let Some(after) = &request.after {
                call = call.query("after", after.as_str());
            }
            json(&url, call.call())
        })
    }

    /// Reads a file's bytes with `GET /v1/changesets/{id}/files/{path}`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`]; a path that is not a file is
    /// [`Error::Server`] with code `NotFound`.
    pub fn read_file(&self, changeset: ObjectId, path: &RepoPath) -> Result<Vec<u8>> {
        let url = self.url(&format!(
            "/v1/changesets/{changeset}/files/{}",
            encode_path(path)
        ));
        self.retrying(|| bytes(&url, self.get(&url).call()))
    }

    /// For each line of the file at `path` in `changeset`, the changeset that last wrote it, with
    /// `GET /v1/changesets/{id}/blame/{path}`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`]; a path that is not a file is [`Error::Server`] with
    /// code `NotFound`, a file with a NUL byte `Malformed`, and a file or history past the bounds
    /// `LimitExceeded`.
    pub fn blame(&self, changeset: ObjectId, path: &RepoPath) -> Result<BlameResponse> {
        let url = self.url(&format!(
            "/v1/changesets/{changeset}/blame/{}",
            encode_path(path)
        ));
        self.retrying(|| json(&url, self.get(&url).call()))
    }

    /// Replays a changeset onto another with `POST /v1/rebase`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::upload_blobs`]; conflicting changes are
    /// [`Error::MergeConflict`], and nothing was created.
    pub fn rebase(&self, request: &RebaseRequest) -> Result<RebaseResponse> {
        self.post_write("/v1/rebase", request)
    }

    /// Undoes a changeset on top of another with `POST /v1/revert`.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::rebase`].
    pub fn revert(&self, request: &RevertRequest) -> Result<RebaseResponse> {
        self.post_write("/v1/revert", request)
    }

    /// Moves a ref to include a changeset with `POST /v1/land`, which
    /// rebases the changeset after every lost race.
    ///
    /// # Errors
    ///
    /// As for [`ServerClient::rebase`]; a landing that lost every attempt is
    /// [`Error::Server`] with code `RefConflict`, and a missing ref is
    /// [`Error::Server`] with code `NotFound`.
    pub fn land(&self, request: &LandRequest) -> Result<LandResponse> {
        self.post_write("/v1/land", request)
    }

    fn post_json<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> Result<T> {
        let url = self.url(path);
        self.retrying(|| json(&url, self.post(&url).send_json(body)))
    }

    /// [`ServerClient::post_json`] for a write.
    fn post_write<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> Result<T> {
        let url = self.url(path);
        self.retrying_write(|| json(&url, self.post(&url).send_json(body)))
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.origin)
    }

    /// Runs `attempt`, and runs it again while a daemon in the path answers
    /// `Unavailable` and attempts remain, waiting longer each time. An
    /// `Unavailable` that outlasts the attempts is returned as it is; the
    /// request is never sent anywhere else.
    fn retrying<T>(&self, attempt: impl Fn() -> Result<T>) -> Result<T> {
        self.retry_while(attempt, |_| true)
    }

    /// [`ServerClient::retrying`] for a write: it is asked again only when the
    /// tier says it refused the request before running or forwarding it
    /// (`processed: false`). Any other `Unavailable` may have followed a write
    /// that ran, so it is returned, never repeated blindly.
    fn retrying_write<T>(&self, attempt: impl Fn() -> Result<T>) -> Result<T> {
        self.retry_while(attempt, |processed| processed == Some(false))
    }

    fn retry_while<T>(
        &self,
        attempt: impl Fn() -> Result<T>,
        repeatable: impl Fn(Option<bool>) -> bool,
    ) -> Result<T> {
        if let Some(refusal) = &self.refusal {
            return Err(refusal.error());
        }
        let mut delay = self.retry.first_delay;
        let mut left = self.retry.attempts.max(1);
        loop {
            left -= 1;
            match attempt() {
                Err(Error::Server {
                    code, processed, ..
                }) if code == "Unavailable" && left > 0 && repeatable(processed) => {
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(MAX_DELAY);
                }
                other => return other,
            }
        }
    }
}

/// How a connection to a server is secured. Certificates are always verified:
/// there is no way to turn that off.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Tls {
    /// A PEM file of the certificates to trust instead of the built-in roots.
    pub ca_file: Option<PathBuf>,
    /// Allow plain `http://` to a host that is not this machine.
    pub allow_insecure_http: bool,
}

impl Tls {
    /// The transport rules for a connection.
    #[must_use]
    pub fn new(ca_file: Option<PathBuf>, allow_insecure_http: bool) -> Self {
        Self {
            ca_file,
            allow_insecure_http,
        }
    }
}

/// Why a client refuses every request.
#[derive(Debug, Clone)]
enum Refusal {
    Insecure(String),
    CaFile(PathBuf, String),
    Credentials(PathBuf, String),
}

impl Refusal {
    fn error(&self) -> Error {
        match self {
            Self::Insecure(url) => Error::InsecureUrl { url: url.clone() },
            Self::CaFile(path, message) => Error::BadCaFile {
                path: path.clone(),
                message: message.clone(),
            },
            Self::Credentials(path, message) => Error::Credentials {
                path: path.clone(),
                message: message.clone(),
            },
        }
    }
}

/// Whether the host of `url` is this machine: `localhost` or a loopback address.
fn is_loopback(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split('/').next().unwrap_or(rest);
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = if let Some(bracketed) = host_port.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or(bracketed)
    } else {
        host_port.split(':').next().unwrap_or(host_port)
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// An agent that trusts exactly the certificates in the PEM file at `path`.
fn agent_trusting(path: &Path) -> std::result::Result<ureq::Agent, String> {
    let pem = std::fs::read(path).map_err(|error| error.to_string())?;
    let mut certificates = Vec::new();
    for item in ureq::tls::parse_pem(&pem) {
        if let ureq::tls::PemItem::Certificate(certificate) = item.map_err(|e| e.to_string())? {
            certificates.push(certificate);
        }
    }
    if certificates.is_empty() {
        return Err("it holds no certificate".to_owned());
    }
    let tls = ureq::tls::TlsConfig::builder()
        .root_certs(ureq::tls::RootCerts::new_with_certs(&certificates))
        .build();
    Ok(ureq::Agent::config_builder()
        .http_status_as_error(false)
        .tls_config(tls)
        .build()
        .into())
}

/// Fetches `ids` with `fetch`, at most [`MAX_FETCH_OBJECTS`] at a time,
/// splitting any part the server refuses with `LimitExceeded` in two until
/// every part is answered, and returns the frames in the order of `ids`.
/// Frame streams have no header, so the parts' answers join end to end.
fn fetch_split(
    ids: &[ObjectId],
    fetch: &mut dyn FnMut(&[ObjectId]) -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    // The parts still to ask for, the next one last.
    let mut pending: Vec<&[ObjectId]> = ids.chunks(MAX_FETCH_OBJECTS).rev().collect();
    while let Some(part) = pending.pop() {
        match fetch(part) {
            Ok(bytes) if out.is_empty() => out = bytes,
            Ok(bytes) => out.extend_from_slice(&bytes),
            Err(Error::Server { code, .. }) if code == "LimitExceeded" && part.len() > 1 => {
                let (first, second) = part.split_at(part.len() / 2);
                pending.push(second);
                pending.push(first);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(out)
}

/// Turns a transport failure or an error status into an [`Error`].
fn checked(
    url: &str,
    response: std::result::Result<Response<Body>, ureq::Error>,
) -> Result<Response<Body>> {
    let mut response = response.map_err(|error| Error::Request {
        url: url.to_owned(),
        message: error.to_string(),
    })?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    match response.body_mut().read_json::<ErrorBody>() {
        Ok(body) if body.code == "MergeConflict" => Err(Error::MergeConflict {
            url: url.to_owned(),
            paths: body.paths,
        }),
        Ok(body) => Err(Error::Server {
            url: url.to_owned(),
            status: status.as_u16(),
            // A refusal for want of a token says what to do about it.
            message: if status.as_u16() == 401 {
                format!(
                    "{}; run gw login, or set GRAFTWOOD_TOKEN (it is sent only to a server named with --server or GRAFTWOOD_SERVER)",
                    body.message
                )
            } else {
                body.message
            },
            code: body.code,
            processed: body.processed,
        }),
        Err(_) => Err(Error::Request {
            url: url.to_owned(),
            message: format!("server answered {status}"),
        }),
    }
}

/// Reads an answer whole, keeping its status and content type.
fn relayed(
    url: &str,
    response: std::result::Result<Response<Body>, ureq::Error>,
) -> Result<Forwarded> {
    let mut response = response.map_err(|error| Error::Request {
        url: url.to_owned(),
        message: error.to_string(),
    })?;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body = response
        .body_mut()
        .with_config()
        .limit(u64::MAX)
        .read_to_vec()
        .map_err(|error| Error::Request {
            url: url.to_owned(),
            message: error.to_string(),
        })?;
    Ok(Forwarded {
        status,
        content_type,
        body,
    })
}

fn json<T: DeserializeOwned>(
    url: &str,
    response: std::result::Result<Response<Body>, ureq::Error>,
) -> Result<T> {
    checked(url, response)?
        .body_mut()
        .with_config()
        .limit(u64::MAX)
        .read_json()
        .map_err(|error| decode_error(url, &error))
}

fn bytes(url: &str, response: std::result::Result<Response<Body>, ureq::Error>) -> Result<Vec<u8>> {
    checked(url, response)?
        .body_mut()
        .with_config()
        .limit(u64::MAX)
        .read_to_vec()
        .map_err(|error| decode_error(url, &error))
}

/// Percent-encodes a repository path for a URL path, keeping its `/`s: every
/// byte but an unreserved character becomes `%XX`.
fn encode_path(path: &RepoPath) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(path.as_str().len());
    for byte in path.as_str().bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 0xF)]));
        }
    }
    encoded
}

fn decode_error(url: &str, error: &ureq::Error) -> Error {
    Error::Decode {
        url: url.to_owned(),
        message: error.to_string(),
    }
}

#[cfg(test)]
mod test;

#[cfg(test)]
mod tls_test;
