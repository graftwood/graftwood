//! The real `graftwood-cache` binary, run as a process.

use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use graftwood_client::{Client, ErrorCode, Options};
use graftwood_core::{BlobId, RepoId};
use graftwood_net::{AllowAll, Listener, NetConfig, serve};
use graftwood_server::InMemoryServer;
use tokio::sync::oneshot;

const BIN: &str = env!("CARGO_BIN_EXE_graftwood-cache");

fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let start = 15_000 + (std::process::id() % 4_000) as u16 * 2;
    let _ = NEXT.compare_exchange(0, start, Ordering::SeqCst, Ordering::SeqCst);
    loop {
        let port = NEXT.fetch_add(1, Ordering::SeqCst);
        assert!(port < 32_000, "ran out of test ports");
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

struct Server {
    port: u16,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn start(port: u16, backing: InMemoryServer) -> Self {
        let (tx, rx) = oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let l = Listener::tcp(("127.0.0.1", port)).await.unwrap();
                    ready.send(l.local_addr().unwrap().port()).unwrap();
                    serve(
                        vec![l],
                        Arc::new(backing),
                        NetConfig::default(),
                        Arc::new(AllowAll),
                        async {
                            let _ = rx.await;
                        },
                    )
                    .await;
                });
        });
        let port = ready_rx.recv().unwrap();
        Self {
            port,
            stop: Some(tx),
            thread: Some(thread),
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.stop.take().map(|s| s.send(()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Cache {
    child: Option<Child>,
    port: u16,
    health: u16,
}

impl Cache {
    fn start(dir: &tempfile::TempDir, upstream: &str) -> Self {
        Self::start_with(dir, upstream, "")
    }

    fn start_with(dir: &tempfile::TempDir, upstream: &str, extra: &str) -> Self {
        let (port, health) = (free_port(), free_port());
        let config: PathBuf = dir.path().join("cache.toml");
        std::fs::write(
            &config,
            format!(
                "[listen]\ntcp = \"127.0.0.1:{port}\"\n[upstream]\naddress = \"{upstream}\"\nattempts = 2\n[store]\nmemory_mb = 16\n[health]\nlisten = \"127.0.0.1:{health}\"\n{extra}"
            ),
        )
        .unwrap();
        let child = Command::new(BIN)
            .env_clear()
            .arg("--config")
            .arg(&config)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            child: Some(child),
            port,
            health,
        }
    }

    fn wait_healthy(&mut self) -> Result<(), String> {
        let addr = format!("127.0.0.1:{}", self.health).parse().unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if graftwood_net::health::check(addr, Duration::from_secs(1)).is_ok() {
                return Ok(());
            }
            if let Some(status) = self.child.as_mut().unwrap().try_wait().unwrap() {
                let mut err = String::new();
                if let Some(mut e) = self.child.as_mut().unwrap().stderr.take() {
                    std::io::Read::read_to_string(&mut e, &mut err).unwrap();
                }
                return Err(format!("exited early ({status}): {err}"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("never became healthy".into())
    }

    fn terminate(&mut self) -> (std::process::ExitStatus, String) {
        let child = self.child.as_mut().unwrap();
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
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    std::io::Read::read_to_string(&mut e, &mut err).unwrap();
                }
                self.child = None;
                return (status, err);
            }
            assert!(Instant::now() < deadline, "the cache did not stop");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn client(&self) -> Client {
        Client::connect_tcp(("127.0.0.1", self.port), &Options::default()).unwrap()
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

#[test]
fn the_cache_process_serves_objects_from_the_server_and_stops_cleanly() {
    let backing = InMemoryServer::in_memory();
    let blob = backing
        .upload_blob(&repo(), b"through the cache".to_vec())
        .unwrap();
    let server = Server::start(0, backing);
    let dir = tempfile::tempdir().unwrap();
    let mut cache = Cache::start(&dir, &format!("127.0.0.1:{}", server.port));
    cache.wait_healthy().unwrap();

    let mut c = cache.client();
    assert!(
        graftwood_tier::Role::from_announcement(&c.server) == Some(graftwood_tier::Role::Cache)
    );
    let content = c.get_blob(&repo(), &blob).unwrap().unwrap();
    assert_eq!(content, b"through the cache");
    assert_eq!(c.get_blob(&repo(), &BlobId::of(b"nothing")).unwrap(), None);
    // Writes are not for a cache.
    assert_eq!(
        c.list_refs(&repo()).unwrap_err().code(),
        Some(ErrorCode::BadRequest)
    );

    let (status, stderr) = cache.terminate();
    assert!(status.success(), "{status:?}\n{stderr}");
    assert!(stderr.contains("stopped"), "{stderr}");
}

#[test]
fn a_cache_starts_without_its_server_and_says_unavailable_until_it_is_there() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let mut cache = Cache::start(&dir, &format!("127.0.0.1:{port}"));
    cache
        .wait_healthy()
        .expect("a cache with no server above it is still well");
    let mut c = cache.client();
    let err = c.get_blob(&repo(), &BlobId::of(b"x")).unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::Unavailable), "{err}");
    c.ping().unwrap();

    let backing = InMemoryServer::in_memory();
    let blob = backing
        .upload_blob(&repo(), b"now it exists".to_vec())
        .unwrap();
    let _server = Server::start(port, backing);
    assert_eq!(
        c.get_blob(&repo(), &blob).unwrap().unwrap(),
        b"now it exists"
    );
}

#[test]
fn a_cache_refuses_an_upstream_that_is_not_a_server() {
    let backing = InMemoryServer::in_memory();
    let server = Server::start(0, backing);
    let dir_one = tempfile::tempdir().unwrap();
    let mut first = Cache::start(&dir_one, &format!("127.0.0.1:{}", server.port));
    first.wait_healthy().unwrap();

    // A second cache pointed at the first is a cache talking to a cache.
    let dir_two = tempfile::tempdir().unwrap();
    let mut second = Cache::start(&dir_two, &format!("127.0.0.1:{}", first.port));
    let err = second.wait_healthy().unwrap_err();
    assert!(
        err.contains("strict") && err.contains("talks only to a server"),
        "{err}"
    );
    assert!(err.contains("exited early (exit status: 1"), "{err}");
}

#[test]
fn configuration_mistakes_exit_2_with_a_clear_message() {
    let run = |args: &[&str], env: &[(&str, &str)]| {
        let out = Command::new(BIN)
            .env_clear()
            .envs(env.iter().copied())
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code().unwrap(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let (code, err) = run(&[], &[]);
    assert_eq!(code, 2);
    assert!(err.contains("nothing to listen on"), "{err}");
    let (code, err) = run(
        &["check-config"],
        &[("GRAFTWOOD_LISTEN_TCP", "127.0.0.1:1")],
    );
    assert_eq!(code, 2);
    assert!(err.contains("talks only to a server"), "{err}");
    let (code, _) = run(
        &["check-config"],
        &[
            ("GRAFTWOOD_LISTEN_TCP", "127.0.0.1:1"),
            ("GRAFTWOOD_UPSTREAM", "127.0.0.1:2"),
        ],
    );
    assert_eq!(code, 0);
    assert_eq!(run(&["--bogus"], &[]).0, 2);
    assert_eq!(run(&["--config", "/no/such.toml"], &[]).0, 2);
    assert_eq!(run(&["--version"], &[]).0, 0);
}

#[test]
fn the_cache_reports_its_hit_rate_at_metrics() {
    let backing = InMemoryServer::in_memory();
    let blob = backing.upload_blob(&repo(), b"measured".to_vec()).unwrap();
    let server = Server::start(0, backing);
    let dir = tempfile::tempdir().unwrap();
    let mut cache = Cache::start(&dir, &format!("127.0.0.1:{}", server.port));
    cache.wait_healthy().unwrap();
    let mut c = cache.client();
    for _ in 0..100 {
        assert!(c.get_blob(&repo(), &blob).unwrap().is_some());
    }
    let addr = format!("127.0.0.1:{}", cache.health).parse().unwrap();
    let text = graftwood_net::health::get(addr, "/metrics", Duration::from_secs(2)).unwrap();
    assert!(
        text.contains("graftwood_upstream_requests_total{tier=\"cache\"} 1\n"),
        "{text}"
    );
    assert!(
        text.contains("graftwood_requests_answered_here_total{tier=\"cache\"} 99\n"),
        "{text}"
    );
    assert!(
        text.contains("graftwood_hit_rate{tier=\"cache\"} 0.99\n"),
        "{text}"
    );
    assert!(
        text.contains("graftwood_store_memory_limit_bytes{tier=\"cache\"} 16777216\n"),
        "{text}"
    );
    // The transport's own figures come with every tier's metrics.
    assert!(
        text.contains("graftwood_wire_requests_total{tier=\"cache\",op=\"get_blob\"} 100\n"),
        "{text}"
    );
    // Only the health and metrics paths are answered.
    assert!(graftwood_net::health::get(addr, "/other", Duration::from_secs(2)).is_err());
}

#[test]
fn a_draining_cache_says_not_ready_while_it_keeps_serving() {
    use graftwood_net::health::get;
    let dir = tempfile::tempdir().unwrap();
    let mut cache = Cache::start_with(&dir, "127.0.0.1:1", "[limits]\nshutdown_delay_secs = 3\n");
    cache.wait_healthy().unwrap();
    let addr = format!("127.0.0.1:{}", cache.health).parse().unwrap();
    let wait = Duration::from_secs(1);
    assert!(get(addr, "/readyz", wait).is_ok());

    let child_id = cache.child.as_ref().unwrap().id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &child_id])
            .status()
            .unwrap()
            .success()
    );
    std::thread::sleep(Duration::from_millis(700));
    assert!(get(addr, "/readyz", wait).unwrap_err().contains("503"));
    assert!(get(addr, "/livez", wait).is_ok());

    let (status, err) = cache.terminate();
    assert!(status.success(), "{err}");
}

#[test]
fn a_cache_enforces_the_same_quotas_as_the_server() {
    use graftwood_client::ErrorCode;
    let dir = tempfile::tempdir().unwrap();
    let mut cache = Cache::start_with(&dir, "127.0.0.1:1", "[quota]\nmax_connections = 1\n");
    cache.wait_healthy().unwrap();
    let _first = cache.client();
    let second = Client::connect_tcp(("127.0.0.1", cache.port), &Options::default())
        .err()
        .expect("over the cap");
    assert_eq!(second.code(), Some(ErrorCode::RateLimited), "{second}");
}
