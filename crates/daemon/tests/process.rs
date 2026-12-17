//! The real `graftwood-daemon` binary, in front of an in-process cache and
//! server, reached over a unix socket as a job on the node would.

use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use graftwood_client::{Client, ErrorCode, Options};
use graftwood_core::{BlobId, RepoId};
use graftwood_net::{AllowAll, Handler, Listener, NetConfig, serve};
use graftwood_server::InMemoryServer;
use graftwood_tier::store::MemoryStore;
use graftwood_tier::{CachingReader, ClientUpstream, ReadHandler, Role, UpstreamConfig};
use tokio::sync::oneshot;

const BIN: &str = env!("CARGO_BIN_EXE_graftwood-daemon");

struct Node {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Node {
    fn start<H: Handler>(role: Role, handler: Arc<H>) -> Self {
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
                    serve(vec![l], handler, config, Arc::new(AllowAll), async {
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

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

fn cache_over(server: &Node) -> Node {
    let up = ClientUpstream::connect(UpstreamConfig {
        role: Role::Cache,
        addr: graftwood_client::config::ServerAddr::Tcp(server.addr.to_string()),
        ca_pem: None,
        token: None,
        max_connections: 4,
        retry: Default::default(),
        timeout: Duration::from_secs(5),
    })
    .unwrap();
    Node::start(
        Role::Cache,
        Arc::new(ReadHandler::new(CachingReader::new(
            up,
            MemoryStore::new(8 << 20, Duration::from_secs(60)),
        ))),
    )
}

struct Daemon(Option<Child>);

impl Daemon {
    fn start(dir: &std::path::Path, upstream: SocketAddr) -> (Self, std::path::PathBuf) {
        Self::start_with(dir, upstream, "")
    }

    fn start_with(
        dir: &std::path::Path,
        upstream: SocketAddr,
        extra: &str,
    ) -> (Self, std::path::PathBuf) {
        let socket = dir.join("gw.sock");
        let config = dir.join("daemon.toml");
        std::fs::write(
            &config,
            format!(
                "[listen]\nunix = \"{}\"\n[upstream]\naddress = \"{upstream}\"\nattempts = 2\n[store]\ndir = \"{}\"\ndisk_mb = 16\nmemory_mb = 16\n{extra}",
                socket.display(),
                dir.join("objects").display()
            ),
        )
        .unwrap();
        let child = Command::new(BIN)
            .env_clear()
            .arg("--config")
            .arg(&config)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        (Self(Some(child)), socket)
    }

    fn wait_for(&mut self, socket: &std::path::Path) -> Client {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(c) = Client::connect_unix(socket, &Options::default()) {
                return c;
            }
            if let Some(status) = self.0.as_mut().unwrap().try_wait().unwrap() {
                let mut err = String::new();
                if let Some(mut e) = self.0.as_mut().unwrap().stderr.take() {
                    std::io::Read::read_to_string(&mut e, &mut err).unwrap();
                }
                panic!("the daemon exited early ({status}): {err}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the daemon never listened");
    }

    fn terminate(&mut self) -> std::process::ExitStatus {
        let child = self.0.as_mut().unwrap();
        assert!(
            Command::new("kill")
                .args(["-TERM", &child.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                self.0 = None;
                return status;
            }
            assert!(Instant::now() < deadline, "the daemon did not stop");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(mut c) = self.0.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[test]
fn jobs_on_a_node_share_the_daemon_over_its_socket_and_it_keeps_what_it_fetched() {
    let backing = InMemoryServer::in_memory();
    let blob = backing
        .upload_blob(&repo(), b"shared by every job".to_vec())
        .unwrap();
    let server = Node::start(Role::Server, Arc::new(backing));
    let cache = cache_over(&server);
    let dir = tempfile::tempdir().unwrap();

    let (mut daemon, socket) = Daemon::start(dir.path(), cache.addr);
    let mut job = daemon.wait_for(&socket);
    assert_eq!(
        graftwood_tier::Role::from_announcement(&job.server),
        Some(Role::Daemon)
    );
    assert_eq!(
        job.get_blob(&repo(), &blob).unwrap().unwrap(),
        b"shared by every job"
    );
    assert_eq!(job.get_blob(&repo(), &BlobId::of(b"nope")).unwrap(), None);
    assert_eq!(
        job.list_refs(&repo()).unwrap_err().code(),
        Some(ErrorCode::BadRequest),
        "writes and queries are not for a daemon"
    );
    assert!(daemon.terminate().success());
    drop(job);

    // The object is on disk. A new daemon with the cache and server gone
    // serves it.
    drop(cache);
    drop(server);
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let nowhere = dead.local_addr().unwrap();
    drop(dead);
    let (mut again, socket) = Daemon::start(dir.path(), nowhere);
    let mut job = again.wait_for(&socket);
    assert_eq!(
        job.get_blob(&repo(), &blob).unwrap().unwrap(),
        b"shared by every job"
    );
    assert!(again.terminate().success());
}

#[test]
fn a_daemon_refuses_a_server_as_its_upstream_and_a_missing_store_dir() {
    let server = Node::start(Role::Server, Arc::new(InMemoryServer::in_memory()));
    let dir = tempfile::tempdir().unwrap();
    let (mut daemon, socket) = Daemon::start(dir.path(), server.addr);
    // The daemon talks only to a cache, so a server above it is refused.
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(s) = daemon.0.as_mut().unwrap().try_wait().unwrap() {
            break s;
        }
        assert!(Instant::now() < deadline, "it should have refused to start");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(status.code(), Some(1));
    let mut err = String::new();
    std::io::Read::read_to_string(
        &mut daemon.0.as_mut().unwrap().stderr.take().unwrap(),
        &mut err,
    )
    .unwrap();
    assert!(err.contains("talks only to a cache"), "{err}");
    assert!(!socket.exists() || Client::connect_unix(&socket, &Options::default()).is_err());

    let out = Command::new(BIN)
        .env_clear()
        .env(
            "GRAFTWOOD_LISTEN_UNIX",
            dir.path().join("s").display().to_string(),
        )
        .env("GRAFTWOOD_UPSTREAM", "127.0.0.1:1")
        .arg("check-config")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("store.dir"));
}

#[test]
fn a_new_node_given_a_snapshot_warms_itself_and_then_needs_nothing_above() {
    use graftwood_core::{Change, FileMode, RepoPath};
    use graftwood_proto::NewChangeset;

    let backing = InMemoryServer::in_memory();
    let mut blobs = Vec::new();
    let mut changes = Vec::new();
    for i in 0..5 {
        let id = backing
            .upload_blob(&repo(), format!("file number {i}").into_bytes())
            .unwrap();
        blobs.push(id);
        changes.push(Change::Upsert {
            path: RepoPath::new(&format!("src/f{i}.txt")).unwrap(),
            blob: id,
            mode: FileMode::Regular,
        });
    }
    let revision = backing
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
    let server = Node::start(Role::Server, Arc::new(backing));
    let cache = cache_over(&server);
    let dir = tempfile::tempdir().unwrap();
    let snapshot = dir.path().join("baked-into-the-image");
    std::fs::write(
        &snapshot,
        format!("graftwood-snapshot 1\n{} project\n", revision.to_hex()),
    )
    .unwrap();

    let (mut daemon, socket) = Daemon::start_with(
        dir.path(),
        cache.addr,
        &format!(
            "[warm]\nsnapshot = \"{}\"\nrefresh_secs = 3600\n",
            snapshot.display()
        ),
    );
    let _ = daemon.wait_for(&socket);
    // Warming happens on its own: wait for the objects to reach the disk.
    let blobs_dir = dir.path().join("objects/blobs");
    let deadline = Instant::now() + Duration::from_secs(20);
    let count = || {
        std::fs::read_dir(&blobs_dir)
            .map(|shards| {
                shards
                    .flatten()
                    .map(|s| std::fs::read_dir(s.path()).map(|f| f.count()).unwrap_or(0))
                    .sum::<usize>()
            })
            .unwrap_or(0)
    };
    while count() < 5 {
        assert!(Instant::now() < deadline, "the daemon never warmed");
        std::thread::sleep(Duration::from_millis(50));
    }

    // Everything above goes away. The daemon still serves the revision.
    drop(cache);
    drop(server);
    let mut job = Client::connect_unix(&socket, &Options::default()).unwrap();
    for (i, id) in blobs.iter().enumerate() {
        assert_eq!(
            job.get_blob(&repo(), id).unwrap().unwrap(),
            format!("file number {i}").into_bytes()
        );
    }
    assert!(daemon.terminate().success());
}
