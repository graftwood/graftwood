//! Connections are authenticated, and requests are made as the identity that
//! authenticated (task 7.1, ADR 0047).

mod common;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::upstream_with;
use graftwood_client::{Client, ClientError, Options};
use graftwood_net::{
    Authenticator, Handler, Identity, Kind, Listener, NetConfig, TokenAuth, issue_to_file, serve,
};
use graftwood_proto::wire::{ErrorCode, Reply, Request, WireError};
use graftwood_tier::{Role, Upstream};
use tokio::sync::oneshot;

/// A server that records who made each request.
struct Recorder {
    seen: Mutex<Vec<String>>,
}

impl Handler for Recorder {
    fn handle(&self, _: Request) -> Reply {
        panic!("the transport must pass the identity");
    }
    fn handle_as(&self, who: &Identity, _: Request) -> Reply {
        self.seen.lock().unwrap().push(who.to_string());
        Err(WireError::new(ErrorCode::BadRequest, "nothing here"))
    }
}

struct Running {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.stop.take().map(|s| s.send(()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn start(role: Role, handler: Arc<Recorder>, auth: Arc<dyn Authenticator>) -> Running {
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
                serve(vec![listener], handler, config, auth, async {
                    let _ = rx.await;
                })
                .await;
            });
    });
    Running {
        addr: ready_rx.recv().unwrap(),
        stop: Some(tx),
        thread: Some(thread),
    }
}

fn connect(addr: SocketAddr, token: &str) -> Result<Client, ClientError> {
    Client::connect_tcp(
        addr,
        &Options {
            credentials: token.as_bytes().to_vec(),
            ..Options::default()
        },
    )
}

fn tokens(dir: &std::path::Path) -> (Arc<TokenAuth>, std::path::PathBuf) {
    let path = dir.join("tokens");
    std::fs::write(&path, "").unwrap();
    let auth =
        TokenAuth::open_with(&path, Box::new(graftwood_net::unix_now), Duration::ZERO).unwrap();
    (Arc::new(auth), path)
}

#[test]
fn every_request_is_made_as_the_identity_that_connected() {
    let dir = tempfile::tempdir().unwrap();
    let (auth, path) = tokens(dir.path());
    let alice = issue_to_file(&path, "alice", Kind::Person, None).unwrap();
    let ci = issue_to_file(&path, "ci-42", Kind::Job, None).unwrap();
    let recorder = Arc::new(Recorder {
        seen: Mutex::default(),
    });
    let server = start(Role::Server, Arc::clone(&recorder), auth);

    let mut a = connect(server.addr, &alice).unwrap();
    let mut b = connect(server.addr, &ci).unwrap();
    // Interleaved, on two live connections: each keeps its own identity.
    for _ in 0..3 {
        let _ = a.ping();
        let _ = b.ping();
    }
    let seen = recorder.seen.lock().unwrap().clone();
    assert_eq!(
        seen.iter().filter(|s| *s == "person:alice").count(),
        3,
        "{seen:?}"
    );
    assert_eq!(
        seen.iter().filter(|s| *s == "job:ci-42").count(),
        3,
        "{seen:?}"
    );
}

#[test]
fn unknown_expired_and_missing_credentials_are_refused_at_the_handshake() {
    let dir = tempfile::tempdir().unwrap();
    let (auth, path) = tokens(dir.path());
    let good = issue_to_file(&path, "good", Kind::Person, None).unwrap();
    let old = issue_to_file(
        &path,
        "old",
        Kind::Person,
        Some(graftwood_net::unix_now() - 1),
    )
    .unwrap();
    let recorder = Arc::new(Recorder {
        seen: Mutex::default(),
    });
    let server = start(Role::Server, Arc::clone(&recorder), auth);

    for bad in ["", "gwt_nope", old.as_str()] {
        match connect(server.addr, bad) {
            Err(ClientError::Server(e)) => assert_eq!(e.code, ErrorCode::Unauthorized, "{bad:?}"),
            Err(other) => panic!("{bad:?}: {other}"),
            Ok(_) => panic!("{bad:?} was let in"),
        }
    }
    assert!(connect(server.addr, &good).is_ok());
    assert!(recorder.seen.lock().unwrap().is_empty(), "no request ran");
}

#[test]
fn revoking_a_token_stops_new_connections_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (auth, path) = tokens(dir.path());
    let victim = issue_to_file(&path, "leaked", Kind::Agent, None).unwrap();
    let other = issue_to_file(&path, "fine", Kind::Agent, None).unwrap();
    let recorder = Arc::new(Recorder {
        seen: Mutex::default(),
    });
    let server = start(Role::Server, recorder, auth);
    assert!(connect(server.addr, &victim).is_ok());

    let text = std::fs::read_to_string(&path).unwrap();
    let kept: Vec<&str> = text.lines().filter(|l| !l.contains(" leaked")).collect();
    std::fs::write(&path, kept.join("\n") + "\n").unwrap();

    assert!(connect(server.addr, &victim).is_err(), "revoked");
    assert!(
        connect(server.addr, &other).is_ok(),
        "others are unaffected"
    );
}

#[test]
fn a_tier_authenticates_to_the_tier_above_with_its_own_service_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (auth, path) = tokens(dir.path());
    let cache_token = issue_to_file(&path, "cache-eu", Kind::Service, None).unwrap();
    let recorder = Arc::new(Recorder {
        seen: Mutex::default(),
    });
    let server = start(Role::Server, Arc::clone(&recorder), auth);

    // No token: the cache is refused, and starting is an error, not a retry.
    let err = upstream_with(Role::Cache, server.addr, None).err().unwrap();
    assert!(
        matches!(&err, ClientError::Server(e) if e.code == ErrorCode::Unauthorized),
        "{err}"
    );
    // With its token it connects, and the server sees a service.
    let up = upstream_with(Role::Cache, server.addr, Some(cache_token)).unwrap();
    let _ = up.changeset(
        &graftwood_core::RepoId::new("r").unwrap(),
        &graftwood_core::ChangesetId::from_bytes([1; 32]),
    );
    let seen = recorder.seen.lock().unwrap().clone();
    assert!(
        !seen.is_empty() && seen.iter().all(|s| s == "service:cache-eu"),
        "{seen:?}"
    );
}
