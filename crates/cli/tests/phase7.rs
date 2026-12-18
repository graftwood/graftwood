//! Phase 7's exit test: clients are authenticated, and per-directory
//! permissions hold on every path that reads or writes, including through the
//! cache and the daemon, with the real `gw` against real tiers.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use graftwood_access::PolicyFile;
use graftwood_client::{Client, Options};
use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::{MoveMode, NewChangeset};
use graftwood_server::InMemoryServer;
use graftwood_server::access::Guarded;
use graftwood_server::net::{
    Handler, Identity, Kind, Listener, NetConfig, TokenAuth, issue_to_file, serve,
};
use graftwood_tier::disk::DiskStore;
use graftwood_tier::store::MemoryStore;
use graftwood_tier::{CachingReader, ClientUpstream, ReadHandler, Role};
use tokio::sync::oneshot;

const GW: &str = env!("CARGO_BIN_EXE_gw");

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

const POLICY: &str = r#"
    [[rule]]
    who = ["person:root"]
    allow = ["read", "write", "admin"]

    [[rule]]
    who = ["person:alice"]
    allow = ["read"]
    [[rule]]
    who = ["person:alice"]
    path = "services/payments"
    allow = ["write"]

    [[rule]]
    who = ["person:mallory"]
    allow = ["read"]
    [[rule]]
    who = ["person:mallory"]
    path = "services/payments/secrets"
    deny = ["read"]
    [[rule]]
    who = ["person:mallory"]
    path = "services/api"
    allow = ["write"]

    [[rule]]
    who = ["job:ci-*"]
    allow = ["read"]

    [[rule]]
    who = ["kind:service"]
    allow = ["read"]
"#;

/// Counts what reaches a handler.
struct Count<H> {
    inner: H,
    requests: Arc<AtomicU64>,
}

impl<H: Handler> Handler for Count<H> {
    fn handle(&self, request: graftwood_proto::wire::Request) -> graftwood_proto::wire::Reply {
        self.handle_as(&Identity::anonymous(), request)
    }

    fn handle_as(
        &self,
        who: &Identity,
        request: graftwood_proto::wire::Request,
    ) -> graftwood_proto::wire::Reply {
        if (1..=4).contains(&request.opcode()) {
            self.requests.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.handle_as(who, request)
    }
}

struct Node {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Node {
    fn start<H: Handler>(role: Role, handler: Arc<H>, auth: Arc<TokenAuth>) -> Self {
        let (tx, rx) = oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let l = Listener::tcp("127.0.0.1:0").await.unwrap();
                    ready.send(l.local_addr().unwrap()).unwrap();
                    let config = NetConfig {
                        server_name: role.announcement(),
                        ..NetConfig::default()
                    };
                    serve(vec![l], handler, config, auth, async {
                        let _ = rx.await;
                    })
                    .await;
                });
        });
        Self {
            addr: ready_rx.recv().unwrap(),
            stop: Some(tx),
            thread: Some(thread),
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        let _ = self.stop.take().map(|s| s.send(()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct World {
    server: Node,
    cache: Node,
    daemon: Node,
    server_requests: Arc<AtomicU64>,
    tokens: HashMap<&'static str, String>,
    head: ChangesetId,
    work: tempfile::TempDir,
    home: tempfile::TempDir,
    _dirs: Vec<tempfile::TempDir>,
}

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn seed(server: &InMemoryServer) -> ChangesetId {
    let mut c = Vec::new();
    for (p, text) in [
        ("README.md", "readme\n"),
        ("services/api/main.rs", "api\n"),
        ("services/payments/pay.rs", "pay\n"),
        ("services/payments/secrets/key.pem", "KEY\n"),
        ("docs/guide.md", "guide\n"),
    ] {
        c.push(Change::Upsert {
            path: RepoPath::new(p).unwrap(),
            blob: server
                .upload_blob(&repo(), text.as_bytes().to_vec())
                .unwrap(),
            mode: FileMode::Regular,
        });
    }
    let id = server
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: vec![],
                changes: c,
                author: "seed".into(),
                message: "seed".into(),
                timestamp_secs: 1,
            },
        )
        .unwrap()
        .id;
    server
        .move_ref(
            &repo(),
            &RefName::new("main").unwrap(),
            None,
            id,
            MoveMode::FastForwardOnly,
        )
        .unwrap();
    id
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let backing = Arc::new(InMemoryServer::in_memory());
        let head = seed(&backing);
        let tokens_path = dir.path().join("tokens");
        let mut tokens = HashMap::new();
        for (name, kind) in [
            ("root", Kind::Person),
            ("alice", Kind::Person),
            ("mallory", Kind::Person),
            ("ci-build", Kind::Job),
            ("cache", Kind::Service),
            ("daemon", Kind::Service),
        ] {
            tokens.insert(name, issue_to_file(&tokens_path, name, kind, None).unwrap());
        }
        let policy_path = dir.path().join("policy.toml");
        std::fs::write(&policy_path, POLICY).unwrap();
        let auth = Arc::new(TokenAuth::open(&tokens_path).unwrap());
        let policy =
            Arc::new(PolicyFile::open_with(&policy_path, Duration::from_millis(50)).unwrap());

        let server_requests = Arc::new(AtomicU64::new(0));
        let counted = Arc::new(Count {
            inner: Guarded::new(backing, Arc::clone(&policy)),
            requests: Arc::clone(&server_requests),
        });
        let server = Node::start(Role::Server, counted, Arc::clone(&auth));

        let up = |role: Role, addr: SocketAddr, token: &str| {
            ClientUpstream::connect(graftwood_tier::UpstreamConfig {
                role,
                addr: graftwood_client::config::ServerAddr::Tcp(addr.to_string()),
                ca_pem: None,
                token: Some(token.to_owned()),
                max_connections: 4,
                retry: graftwood_client::pool::RetryPolicy::default(),
                timeout: Duration::from_secs(5),
            })
            .unwrap()
        };
        let cache_handler = Arc::new(
            ReadHandler::new(CachingReader::new(
                up(Role::Cache, server.addr, &tokens["cache"]),
                MemoryStore::new(32 << 20, Duration::from_secs(30)),
            ))
            .with_policy(Arc::clone(&policy)),
        );
        let cache = Node::start(Role::Cache, cache_handler, Arc::clone(&auth));
        let store_dir = tempfile::tempdir().unwrap();
        let daemon_handler = Arc::new(
            ReadHandler::new(CachingReader::new(
                up(Role::Daemon, cache.addr, &tokens["daemon"]),
                DiskStore::open(store_dir.path(), 32 << 20, 1 << 20, Duration::from_secs(30))
                    .unwrap(),
            ))
            .with_policy(Arc::clone(&policy)),
        );
        let daemon = Node::start(Role::Daemon, daemon_handler, auth);
        Self {
            server,
            cache,
            daemon,
            server_requests,
            tokens,
            head,
            work: tempfile::tempdir().unwrap(),
            home: tempfile::tempdir().unwrap(),
            _dirs: vec![dir, store_dir],
        }
    }

    fn gw_in(&self, dir: &Path, who: Option<&str>, args: &[&str]) -> Run {
        // Each person has their own home, and so their own local cache: the
        // cache of one user is not another's to read, as with any file.
        let home = self.home.path().join(who.unwrap_or("nobody"));
        std::fs::create_dir_all(&home).unwrap();
        let mut cmd = Command::new(GW);
        cmd.env_clear()
            .env("HOME", &home)
            .env("GW_SERVER", self.server.addr.to_string())
            .env("GW_CACHE_TIER", self.cache.addr.to_string())
            .env("GW_DAEMON", self.daemon.addr.to_string())
            .env("GW_REPO", "project")
            .env("GW_AUTHOR", "Tester <t@example.com>")
            .current_dir(dir)
            .args(args);
        if let Some(who) = who {
            cmd.env("GW_TOKEN", &self.tokens[who]);
        }
        let out = cmd.output().unwrap();
        Run {
            code: out.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&out.stdout).into_owned(),
            err: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn gw(&self, who: Option<&str>, args: &[&str]) -> Run {
        self.gw_in(self.work.path(), who, args)
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.work.path().join(name)
    }

    fn client(&self, who: &str, addr: SocketAddr) -> Client {
        Client::connect_tcp(
            addr,
            &Options {
                credentials: self.tokens[who].as_bytes().to_vec(),
                ..Options::default()
            },
        )
        .unwrap()
    }
}

#[test]
fn only_authenticated_people_get_in_and_each_sees_and_changes_only_what_the_policy_allows() {
    let w = World::new();

    // ---- authentication: nothing without a good token, at any tier ----
    let run = w.gw(None, &["--json", "refs"]);
    assert_eq!(run.code, 5, "{}{}", run.out, run.err);
    let run = w.gw(Some("alice"), &["refs"]);
    assert_eq!(run.code, 0, "{}", run.err);
    let bad = Command::new(GW)
        .env_clear()
        .env("HOME", w.home.path())
        .env("GW_SERVER", w.server.addr.to_string())
        .env("GW_REPO", "project")
        .env("GW_TOKEN", "gwt_not-a-token")
        .arg("refs")
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(5));
    for addr in [w.server.addr, w.cache.addr, w.daemon.addr] {
        assert!(
            Client::connect_tcp(addr, &Options::default()).is_err(),
            "{addr} let in a client with no token"
        );
    }

    // ---- a full reader checks everything out, through the daemon and the cache ----
    let run = w.gw(Some("alice"), &["checkout", "main", "alice-wc"]);
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    assert!(w.dir("alice-wc/services/payments/secrets/key.pem").exists());
    let after_first = w.server_requests.load(Ordering::SeqCst);
    assert!(after_first > 0);
    let run = w.gw(Some("alice"), &["checkout", "main", "alice-wc2"]);
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    assert_eq!(
        w.server_requests.load(Ordering::SeqCst),
        after_first,
        "the second checkout was served by the tiers, not the server"
    );

    // ---- a partial reader cannot get the secrets by any road ----
    let run = w.gw(Some("mallory"), &["checkout", "main", "mallory-full"]);
    assert_eq!(
        run.code, 5,
        "a full checkout includes what they may not read: {}{}",
        run.out, run.err
    );
    assert!(!w.dir("mallory-full/services/payments/secrets").exists());
    let key = BlobId::of(b"KEY\n");
    for addr in [w.daemon.addr, w.cache.addr, w.server.addr] {
        let mut c = w.client("mallory", addr);
        let r = c.get_blob(&repo(), &key);
        assert!(
            matches!(&r, Err(graftwood_client::ClientError::Server(e)) if e.code == graftwood_client::ErrorCode::Forbidden),
            "{addr}: {r:?}"
        );
    }
    // What they may read, they can have, sparsely, by way of the server.
    let run = w.gw(
        Some("mallory"),
        &["checkout", "main", "mallory-wc", "--sparse", "services/api"],
    );
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    assert_eq!(
        std::fs::read_to_string(w.dir("mallory-wc/services/api/main.rs")).unwrap(),
        "api\n"
    );
    assert!(!w.dir("mallory-wc/services/payments").exists());

    // ---- writes: only where write is allowed ----
    let wc = w.dir("mallory-wc");
    std::fs::write(wc.join("services/api/main.rs"), "api changed\n").unwrap();
    let run = w.gw_in(
        &wc,
        Some("mallory"),
        &["commit", "-m", "api tweak", "--land"],
    );
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    assert!(run.out.contains("landed on main"), "{}", run.out);

    std::fs::write(wc.join("README.md"), "mallory was here\n").unwrap();
    let run = w.gw_in(&wc, Some("mallory"), &["commit", "-m", "readme"]);
    assert_eq!(run.code, 5, "no write on README: {}{}", run.out, run.err);
    let status = w.gw_in(&wc, Some("mallory"), &["status"]);
    assert!(
        status.out.contains("README.md"),
        "the edit is still there, uncommitted"
    );

    // Alice reads everything and writes payments only.
    let alice = w.dir("alice-wc");
    std::fs::write(alice.join("services/payments/pay.rs"), "pay changed\n").unwrap();
    let run = w.gw_in(
        &alice,
        Some("alice"),
        &["commit", "-m", "payments tweak", "--land"],
    );
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    std::fs::write(alice.join("services/api/main.rs"), "alice edit\n").unwrap();
    let run = w.gw_in(
        &alice,
        Some("alice"),
        &["commit", "-m", "api by alice", "services/api"],
    );
    assert_eq!(run.code, 5, "{}{}", run.out, run.err);

    // ---- refs are an admin's ----
    let mut alice_c = w.client("alice", w.server.addr);
    let main = RefName::new("main").unwrap();
    let head = alice_c.get_ref(&repo(), &main).unwrap().unwrap();
    assert_ne!(head, w.head, "two landings happened");
    let moved = alice_c.move_ref(&repo(), &main, Some(head), w.head, MoveMode::Force);
    assert!(
        matches!(&moved, Err(graftwood_client::ClientError::Server(e)) if e.code == graftwood_client::ErrorCode::Forbidden)
    );
    assert_eq!(
        alice_c.get_ref(&repo(), &main).unwrap(),
        Some(head),
        "main did not move"
    );

    // ---- CI asks what a change did, with a job's own token and no checkout ----
    let empty = w.dir("ci");
    std::fs::create_dir_all(&empty).unwrap();
    let run = w.gw_in(
        &empty,
        Some("ci-build"),
        &["--json", "compare", &w.head.to_hex(), "main"],
    );
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    let v: serde_json::Value = serde_json::from_str(&run.out).unwrap();
    let paths: Vec<&str> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["services/api/main.rs", "services/payments/pay.rs"]);
    // A job may read, and may not write.
    let run = w.gw_in(
        &empty,
        Some("ci-build"),
        &["--json", "blame", "README.md", "--rev", "main"],
    );
    assert_eq!(run.code, 0, "{}{}", run.out, run.err);
    let mut ci = w.client("ci-build", w.server.addr);
    assert!(ci.upload_blob(&repo(), b"x").is_err());

    // ---- the tiers' own identities cannot be used as a back door to write ----
    let mut cache_identity = w.client("cache", w.server.addr);
    assert!(
        cache_identity.get_blob(&repo(), &key).is_ok(),
        "a tier reads everything"
    );
    assert!(
        cache_identity.upload_blob(&repo(), b"x").is_err(),
        "and writes nothing"
    );
}
