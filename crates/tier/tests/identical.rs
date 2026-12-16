//! The three tiers answer the same object requests with the same bytes, and
//! each talks only to the one above it (task 6.1, ADR 0042).

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use graftwood_client::config::ServerAddr;
use graftwood_client::pool::RetryPolicy;
use graftwood_client::{Client, ClientError, ErrorCode, Options};
use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RepoId, RepoPath, TreeId};
use graftwood_net::{AllowAll, Handler, Listener, NetConfig, serve};
use graftwood_proto::NewChangeset;
use graftwood_proto::wire::{Request, encode_reply};
use graftwood_server::InMemoryServer;
use graftwood_tier::{ClientUpstream, PassThrough, ReadHandler, Role, UpstreamConfig};
use tokio::sync::oneshot;

/// A tier running on its own thread.
struct Node {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Node {
    fn start<H: Handler>(role: Role, handler: H) -> Self {
        let (tx, rx) = oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let listener = Listener::tcp("127.0.0.1:0").await.unwrap();
                    ready.send(listener.local_addr().unwrap()).unwrap();
                    let config = NetConfig {
                        server_name: role.announcement(),
                        ..NetConfig::default()
                    };
                    serve(
                        vec![listener],
                        Arc::new(handler),
                        config,
                        Arc::new(AllowAll),
                        async {
                            let _ = rx.await;
                        },
                    )
                    .await;
                });
        });
        Self {
            addr: ready_rx.recv().unwrap(),
            stop: Some(tx),
            thread: Some(thread),
        }
    }

    fn stop(&mut self) {
        let _ = self.stop.take().map(|s| s.send(()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    fn client(&self) -> Client {
        Client::connect_tcp(self.addr, &Options::default()).unwrap()
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.stop();
    }
}

fn upstream(role: Role, addr: SocketAddr) -> Result<Arc<ClientUpstream>, ClientError> {
    ClientUpstream::connect(UpstreamConfig {
        role,
        addr: ServerAddr::Tcp(addr.to_string()),
        ca_pem: None,
        token: None,
        max_connections: 4,
        retry: RetryPolicy {
            attempts: 2,
            first_pause: Duration::from_millis(1),
            longest_pause: Duration::from_millis(2),
        },
        timeout: Duration::from_secs(5),
    })
}

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

struct Ids {
    changeset: ChangesetId,
    tree: TreeId,
    blob: BlobId,
}

fn seed(server: &InMemoryServer) -> Ids {
    let mut changes = Vec::new();
    let mut blob = None;
    for (path, text) in [("README.md", "readme\n"), ("src/lib.rs", "lib\n")] {
        let id = server
            .upload_blob(&repo(), text.as_bytes().to_vec())
            .unwrap();
        blob.get_or_insert(id);
        changes.push(Change::Upsert {
            path: RepoPath::new(path).unwrap(),
            blob: id,
            mode: FileMode::Regular,
        });
    }
    let created = server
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
        .unwrap();
    let tree = server.get_root_tree_of(&created.id);
    Ids {
        changeset: created.id,
        tree,
        blob: blob.unwrap(),
    }
}

trait RootTree {
    fn get_root_tree_of(&self, id: &ChangesetId) -> TreeId;
}

impl RootTree for InMemoryServer {
    fn get_root_tree_of(&self, id: &ChangesetId) -> TreeId {
        use graftwood_proto::ObjectService;
        self.get_root_tree(&repo(), id).unwrap().unwrap()
    }
}

struct Stack {
    server: Node,
    cache: Node,
    daemon: Node,
    ids: Ids,
}

fn stack() -> Stack {
    let backing = InMemoryServer::in_memory();
    let ids = seed(&backing);
    let server = Node::start(Role::Server, backing);
    let cache = Node::start(
        Role::Cache,
        ReadHandler::new(PassThrough(upstream(Role::Cache, server.addr).unwrap())),
    );
    let daemon = Node::start(
        Role::Daemon,
        ReadHandler::new(PassThrough(upstream(Role::Daemon, cache.addr).unwrap())),
    );
    Stack {
        server,
        cache,
        daemon,
        ids,
    }
}

fn script(ids: &Ids) -> Vec<Request> {
    let r = repo();
    let ghost_c = ChangesetId::from_bytes([7; 32]);
    let ghost_t = TreeId::from_bytes([8; 32]);
    let ghost_b = BlobId::from_bytes([9; 32]);
    vec![
        Request::Ping,
        Request::GetChangeset {
            repo: r.clone(),
            id: ids.changeset,
        },
        Request::GetChangeset {
            repo: r.clone(),
            id: ghost_c,
        },
        Request::GetRootTree {
            repo: r.clone(),
            changeset: ids.changeset,
        },
        Request::GetRootTree {
            repo: r.clone(),
            changeset: ghost_c,
        },
        Request::GetTree {
            repo: r.clone(),
            id: ids.tree,
        },
        Request::GetTree {
            repo: r.clone(),
            id: ghost_t,
        },
        Request::GetBlob {
            repo: r.clone(),
            id: ids.blob,
        },
        Request::GetBlob {
            repo: r,
            id: ghost_b,
        },
    ]
}

/// The bytes a request is answered with.
fn answer(client: &mut Client, request: Request) -> Vec<u8> {
    match client.call(request) {
        Ok(response) => encode_reply(1, &Ok(response)),
        Err(ClientError::Server(err)) => encode_reply(1, &Err(err)),
        Err(other) => panic!("{other}"),
    }
}

#[test]
fn the_three_tiers_answer_every_object_request_with_the_same_bytes() {
    let s = stack();
    let (mut a, mut b, mut c) = (s.server.client(), s.cache.client(), s.daemon.client());
    for request in script(&s.ids) {
        let from_server = answer(&mut a, request.clone());
        assert_eq!(
            answer(&mut b, request.clone()),
            from_server,
            "cache: {request:?}"
        );
        assert_eq!(
            answer(&mut c, request.clone()),
            from_server,
            "daemon: {request:?}"
        );
        // And again, now that the tiers have seen it.
        assert_eq!(
            answer(&mut c, request.clone()),
            from_server,
            "daemon, second time: {request:?}"
        );
    }
}

#[test]
fn a_tier_serves_only_object_reads_and_says_where_the_rest_goes() {
    let s = stack();
    let list = Request::ListRefs { repo: repo() };
    assert!(s.server.client().call(list.clone()).is_ok());
    for node in [&s.cache, &s.daemon] {
        let err = node.client().call(list.clone()).unwrap_err();
        assert_eq!(err.code(), Some(ErrorCode::BadRequest));
        assert!(err.to_string().contains("send it to the server"), "{err}");
        // The connection survives, and reads still work.
        let mut c = node.client();
        assert!(c.call(list.clone()).is_err());
        c.ping().unwrap();
    }
}

#[test]
fn tiers_announce_themselves_and_clients_can_see_it() {
    let s = stack();
    assert_eq!(
        Role::from_announcement(&s.server.client().server),
        Some(Role::Server)
    );
    assert_eq!(
        Role::from_announcement(&s.cache.client().server),
        Some(Role::Cache)
    );
    assert_eq!(
        Role::from_announcement(&s.daemon.client().server),
        Some(Role::Daemon)
    );
}

#[test]
fn tiering_is_strict() {
    let s = stack();
    let refused = |role, addr| {
        let err = upstream(role, addr)
            .err()
            .expect("the connection must be refused");
        assert!(
            err.to_string().contains("strict"),
            "{role} -> {addr}: {err}"
        );
    };
    refused(Role::Daemon, s.server.addr); // skipping the cache
    refused(Role::Cache, s.cache.addr); // sideways
    refused(Role::Cache, s.daemon.addr); // downwards
    refused(Role::Daemon, s.daemon.addr);
    let err = upstream(Role::Server, s.server.addr).err().unwrap();
    assert!(err.to_string().contains("no upstream"), "{err}");
    // The permitted ways work.
    assert!(upstream(Role::Cache, s.server.addr).is_ok());
    assert!(upstream(Role::Daemon, s.cache.addr).is_ok());
}

#[test]
fn an_outage_above_is_reported_as_unavailable_not_as_a_failure_of_this_tier() {
    let mut s = stack();
    s.server.stop();
    let err = s
        .cache
        .client()
        .call(Request::GetBlob {
            repo: repo(),
            id: s.ids.blob,
        })
        .unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::Unavailable), "{err}");
    assert!(err.is_transient());
    let err = s
        .daemon
        .client()
        .call(Request::GetBlob {
            repo: repo(),
            id: s.ids.blob,
        })
        .unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::Unavailable), "{err}");
}
