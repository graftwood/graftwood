//! A tier must not serve around the permission policy: what a full reader
//! made it hold is not served to anyone who may not read the whole
//! repository (task 7.3, ADR 0049).

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use graftwood_access::PolicyFile;
use graftwood_client::fetch::ObjectSource;
use graftwood_client::tiers::Fallback;
use graftwood_client::{Client, ClientError, ErrorCode, Options};
use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RepoId, RepoPath, TreeEntry, TreeId};
use graftwood_net::{Kind, TokenAuth, issue_to_file};
use graftwood_proto::NewChangeset;
use graftwood_server::InMemoryServer;
use graftwood_server::access::Guarded;
use graftwood_tier::disk::DiskStore;
use graftwood_tier::{CachingReader, ClientUpstream, ReadHandler, Role};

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
    who = ["person:mallory"]
    allow = ["read"]
    [[rule]]
    who = ["person:mallory"]
    path = "secrets"
    deny = ["read"]
    [[rule]]
    who = ["person:dave"]
    path = "services/api"
    allow = ["read"]
    [[rule]]
    who = ["kind:service"]
    allow = ["read"]
"#;

struct World {
    dir: tempfile::TempDir,
    tokens: std::collections::HashMap<&'static str, String>,
    policy_path: PathBuf,
    auth: Arc<TokenAuth>,
    policy: Arc<PolicyFile>,
    changeset: ChangesetId,
    server: Node,
    requests: Arc<dyn Fn() -> u64>,
}

fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let backing = Arc::new(InMemoryServer::in_memory());
    let mut changes = Vec::new();
    for (p, c) in [
        ("README.md", "readme"),
        ("services/api/main.rs", "api"),
        ("secrets/key.pem", "KEY"),
    ] {
        changes.push(Change::Upsert {
            path: RepoPath::new(p).unwrap(),
            blob: backing.upload_blob(&repo(), c.as_bytes().to_vec()).unwrap(),
            mode: FileMode::Regular,
        });
    }
    let changeset = backing
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: vec![],
                changes,
                author: "t".into(),
                message: "m".into(),
                timestamp_secs: 1,
            },
        )
        .unwrap()
        .id;

    let tokens_path = dir.path().join("tokens");
    let mut tokens = std::collections::HashMap::new();
    for (name, kind) in [
        ("root", Kind::Person),
        ("alice", Kind::Person),
        ("mallory", Kind::Person),
        ("dave", Kind::Person),
        ("eve", Kind::Person),
        ("cache", Kind::Service),
        ("daemon", Kind::Service),
    ] {
        tokens.insert(name, issue_to_file(&tokens_path, name, kind, None).unwrap());
    }
    let policy_path = dir.path().join("policy.toml");
    std::fs::write(&policy_path, POLICY).unwrap();
    let auth = Arc::new(TokenAuth::open(&tokens_path).unwrap());
    let policy = Arc::new(PolicyFile::open_with(&policy_path, Duration::ZERO).unwrap());
    let counted = Arc::new(Counting::new(Guarded::new(backing, Arc::clone(&policy))));
    let seen = Arc::clone(&counted);
    let requests: Arc<dyn Fn() -> u64> = Arc::new(move || seen.object_requests());
    let server = Node::start_auth(Role::Server, counted, auth.clone());
    World {
        dir,
        tokens,
        policy_path,
        auth,
        policy,
        changeset,
        server,
        requests,
    }
}

impl World {
    fn upstream(&self, role: Role, addr: std::net::SocketAddr) -> Arc<ClientUpstream> {
        upstream_with(role, addr, Some(self.tokens[role.name()].clone())).unwrap()
    }

    /// A cache that enforces the policy, in front of the server.
    fn cache(&self) -> (Node, Arc<ReadHandler<CachingReader<Arc<ClientUpstream>>>>) {
        let handler = Arc::new(
            ReadHandler::new(CachingReader::new(
                self.upstream(Role::Cache, self.server.addr),
                graftwood_tier::store::MemoryStore::new(8 << 20, Duration::from_secs(60)),
            ))
            .with_policy(Arc::clone(&self.policy)),
        );
        (
            Node::start_auth(Role::Cache, Arc::clone(&handler), self.auth.clone()),
            handler,
        )
    }

    fn connect(&self, addr: std::net::SocketAddr, who: &str) -> Client {
        Client::connect_tcp(
            addr,
            &Options {
                credentials: self.tokens[who].as_bytes().to_vec(),
                ..Options::default()
            },
        )
        .unwrap()
    }

    fn tree_of(&self, dir: &str) -> TreeId {
        let mut c = self.connect(self.server.addr, "root");
        let mut id = c.get_root_tree(&repo(), &self.changeset).unwrap().unwrap();
        for name in dir.split('/').filter(|n| !n.is_empty()) {
            let tree = c.get_tree(&repo(), &id).unwrap().unwrap();
            id = match tree.get(name).unwrap() {
                TreeEntry::Dir(d) => *d,
                other => panic!("{other:?}"),
            };
        }
        id
    }
}

fn forbidden<T: std::fmt::Debug>(r: Result<T, ClientError>) -> bool {
    matches!(&r, Err(ClientError::Server(e)) if e.code == ErrorCode::Forbidden)
}

#[test]
fn a_cache_does_not_serve_what_a_full_reader_made_it_hold_to_anyone_else() {
    let w = world();
    let (cache, handler) = w.cache();
    let secret = BlobId::of(b"KEY");
    let secrets_tree = w.tree_of("secrets");

    // Alice may read everything. Her read puts the secret in the cache.
    let mut alice = w.connect(cache.addr, "alice");
    assert!(alice.get_blob(&repo(), &secret).unwrap().is_some());
    let before = (w.requests)();
    assert!(
        alice.get_blob(&repo(), &secret).unwrap().is_some(),
        "served from the cache"
    );
    assert_eq!((w.requests)(), before, "without asking the server");

    // Mallory and Dave may not read it, and the cache has it, but will not serve it.
    for who in ["mallory", "dave", "eve"] {
        let mut c = w.connect(cache.addr, who);
        assert!(forbidden(c.get_blob(&repo(), &secret)), "{who}");
        assert!(forbidden(c.get_tree(&repo(), &secrets_tree)), "{who}");
        assert!(forbidden(c.get_changeset(&repo(), &w.changeset)), "{who}");
        assert!(forbidden(c.get_root_tree(&repo(), &w.changeset)), "{who}");
    }
    assert_eq!(handler.denied(), 12);
    assert_eq!((w.requests)(), before, "refusing cost the server nothing");
    // Not even something they could read at the server, because the cache cannot tell.
    let mut dave = w.connect(cache.addr, "dave");
    assert!(forbidden(dave.get_blob(&repo(), &BlobId::of(b"api"))));
}

#[test]
fn a_caller_with_partial_access_falls_back_to_the_server_which_decides() {
    let w = world();
    let (cache, _) = w.cache();
    // Warm the cache as a full reader.
    let mut alice = w.connect(cache.addr, "alice");
    alice.get_blob(&repo(), &BlobId::of(b"api")).unwrap();

    let (cache_addr, server_addr) = (cache.addr, w.server.addr);
    let tokens = w.tokens.clone();
    let mut reads = Fallback::new(vec!["cache".into(), "server".into()], move |i| {
        Client::connect_tcp(
            if i == 0 { cache_addr } else { server_addr },
            &Options {
                credentials: tokens["dave"].as_bytes().to_vec(),
                ..Options::default()
            },
        )
    });
    // What Dave may read arrives, by way of the server.
    let (_, blob) = reads.blob(&repo(), &BlobId::of(b"api")).unwrap().unwrap();
    assert_eq!(blob.content(), b"api");
    // What he may not is refused by the server too.
    assert!(forbidden(reads.blob(&repo(), &BlobId::of(b"KEY"))));
    let stats = reads.stats();
    assert!(stats[0].failed >= 1 && stats[0].served == 0, "{stats:?}");
    assert!(stats[1].served >= 1, "{stats:?}");
}

#[test]
fn a_daemon_enforces_the_same_rule_and_serves_a_full_reader_from_disk() {
    let w = world();
    let (cache, _) = w.cache();
    let dir = tempfile::tempdir().unwrap();
    let handler = Arc::new(
        ReadHandler::new(CachingReader::new(
            upstream_with(Role::Daemon, cache.addr, Some(w.tokens["daemon"].clone())).unwrap(),
            DiskStore::open(dir.path(), 8 << 20, 1 << 20, Duration::from_secs(60)).unwrap(),
        ))
        .with_policy(Arc::clone(&w.policy)),
    );
    let daemon = Node::start_auth(Role::Daemon, Arc::clone(&handler), w.auth.clone());
    let secret = BlobId::of(b"KEY");

    let mut alice = w.connect(daemon.addr, "alice");
    assert!(alice.get_blob(&repo(), &secret).unwrap().is_some());
    let mut mallory = w.connect(daemon.addr, "mallory");
    assert!(forbidden(mallory.get_blob(&repo(), &secret)));
    assert_eq!(handler.denied(), 1);
    // The daemon's own identity is what the cache saw.
    assert!(alice.get_blob(&repo(), &secret).unwrap().is_some());
}

#[test]
fn a_changed_policy_applies_to_what_is_already_cached() {
    let w = world();
    let (cache, _) = w.cache();
    let mut alice = w.connect(cache.addr, "alice");
    let key = BlobId::of(b"KEY");
    assert!(alice.get_blob(&repo(), &key).unwrap().is_some());
    // Alice loses access to the secrets: from now on the cache refuses her too.
    std::fs::write(
        &w.policy_path,
        POLICY.replace(
            "who = [\"person:alice\"]\n    allow = [\"read\"]",
            "who = [\"person:alice\"]\n    allow = [\"read\"]\n    [[rule]]\n    who = [\"person:alice\"]\n    path = \"secrets\"\n    deny = [\"read\"]",
        ),
    )
    .unwrap();
    assert!(forbidden(alice.get_blob(&repo(), &key)));
    // And the server's view of the same file agrees.
    let mut direct = w.connect(w.server.addr, "alice");
    assert!(forbidden(direct.get_blob(&repo(), &key)));
    let _ = &w.dir;
}

#[test]
fn a_tier_with_no_policy_serves_any_authenticated_caller_as_before() {
    let w = world();
    let handler = Arc::new(ReadHandler::new(CachingReader::new(
        w.upstream(Role::Cache, w.server.addr),
        graftwood_tier::store::MemoryStore::new(1 << 20, Duration::from_secs(60)),
    )));
    let cache = Node::start_auth(Role::Cache, handler, w.auth.clone());
    // No policy at the tier is what it was: it relies on authentication only.
    // (That is a deployment choice, and why the ADR says to set one.)
    let mut eve = w.connect(cache.addr, "eve");
    assert!(
        eve.get_blob(&repo(), &BlobId::of(b"readme"))
            .unwrap()
            .is_some()
    );
}
