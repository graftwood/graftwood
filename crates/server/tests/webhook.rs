//! Webhooks deliver ref updates to a real HTTP receiver (task 7.5, ADR 0050).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use graftwood_core::{Change, ChangesetId, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::{MoveMode, NewChangeset};
use graftwood_server::InMemoryServer;
use graftwood_server::webhook::{HttpSender, Timing, Webhook, start, verify};

fn repo() -> RepoId {
    RepoId::new("mono").unwrap()
}

#[derive(Clone, Debug)]
struct Received {
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

/// A receiver that answers from a script and remembers what it was sent.
struct Receiver {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<Received>>>,
    /// Statuses to answer with, oldest first; 200 once it runs out.
    script: Arc<Mutex<Vec<u16>>>,
    stop: Arc<AtomicBool>,
}

impl Receiver {
    fn start() -> Self {
        Self::start_on("127.0.0.1:0")
    }

    fn start_on(addr: &str) -> Self {
        let listener = TcpListener::bind(addr).unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let script = Arc::new(Mutex::new(Vec::<u16>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, sc, st) = (Arc::clone(&seen), Arc::clone(&script), Arc::clone(&stop));
        std::thread::spawn(move || {
            while !st.load(Ordering::SeqCst) {
                let Ok((mut conn, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                };
                conn.set_nonblocking(false).unwrap();
                conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut raw = Vec::new();
                let mut buf = [0u8; 4096];
                let (headers, body) = loop {
                    let n = conn.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        break (HashMap::new(), Vec::new());
                    }
                    raw.extend_from_slice(&buf[..n]);
                    if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&raw[..end]).into_owned();
                        let headers: HashMap<String, String> = head
                            .lines()
                            .skip(1)
                            .filter_map(|l| l.split_once(": "))
                            .map(|(k, v)| (k.to_ascii_lowercase(), v.to_owned()))
                            .collect();
                        let len: usize = headers
                            .get("content-length")
                            .and_then(|v| v.parse().ok())
                            .unwrap_or(0);
                        while raw.len() < end + 4 + len {
                            let n = conn.read(&mut buf).unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            raw.extend_from_slice(&buf[..n]);
                        }
                        break (headers, raw[end + 4..].to_vec());
                    }
                };
                let status = {
                    let mut script = sc.lock().unwrap();
                    if script.is_empty() {
                        200
                    } else {
                        script.remove(0)
                    }
                };
                s.lock().unwrap().push(Received { headers, body });
                let _ = write!(
                    conn,
                    "HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
            }
        });
        Self {
            addr,
            seen,
            script,
            stop,
        }
    }

    fn url(&self) -> String {
        format!("http://{}/hook", self.addr)
    }

    fn seen(&self) -> Vec<Received> {
        self.seen.lock().unwrap().clone()
    }

    fn wait_for(&self, n: usize) -> Vec<Received> {
        let until = Instant::now() + Duration::from_secs(10);
        while self.seen.lock().unwrap().len() < n && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
        self.seen()
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn fast() -> Timing {
    Timing {
        first_pause: Duration::from_millis(20),
        longest_pause: Duration::from_millis(80),
        give_up_after: Duration::from_secs(60),
        request_timeout: Duration::from_secs(2),
    }
}

fn hook(url: String) -> Webhook {
    Webhook {
        name: "ci".into(),
        url,
        repo: repo(),
        refs: vec![],
        secret: Some(b"s3cret".to_vec()),
        paths: false,
        from_beginning: false,
    }
}

fn commit(
    server: &InMemoryServer,
    parent: Option<ChangesetId>,
    file: &str,
    msg: &str,
) -> ChangesetId {
    let blob = server
        .upload_blob(&repo(), msg.as_bytes().to_vec())
        .unwrap();
    server
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: parent.into_iter().collect(),
                changes: vec![Change::Upsert {
                    path: RepoPath::new(file).unwrap(),
                    blob,
                    mode: FileMode::Regular,
                }],
                author: "Dev <dev@example.com>".into(),
                message: msg.into(),
                timestamp_secs: 1_700_000_000,
            },
        )
        .unwrap()
        .id
}

fn move_ref(server: &InMemoryServer, name: &str, to: ChangesetId) {
    let name = RefName::new(name).unwrap();
    let current = server.get_ref(&repo(), &name).unwrap();
    server
        .move_ref(&repo(), &name, current, to, MoveMode::FastForwardOnly)
        .unwrap();
}

fn json(r: &Received) -> serde_json::Value {
    serde_json::from_slice(&r.body).unwrap()
}

fn sender() -> Arc<HttpSender> {
    Arc::new(HttpSender::new(Duration::from_secs(2)))
}

#[test]
fn each_update_is_delivered_once_in_order_with_a_signature_the_receiver_can_check() {
    let server = Arc::new(InMemoryServer::in_memory());
    let rx = Receiver::start();
    let dir = tempfile::tempdir().unwrap();
    let running = start(
        Arc::clone(&server),
        hook(rx.url()),
        dir.path(),
        sender(),
        fast(),
    )
    .unwrap();

    let c1 = commit(&server, None, "a.txt", "first");
    move_ref(&server, "main", c1);
    let c2 = commit(&server, Some(c1), "b.txt", "second");
    move_ref(&server, "main", c2);

    let got = rx.wait_for(2);
    assert_eq!(got.len(), 2, "{got:?}");
    let (a, b) = (json(&got[0]), json(&got[1]));
    assert_eq!(
        (a["event"].as_str(), b["event"].as_str()),
        (Some("ref.created"), Some("ref.moved"))
    );
    assert_eq!((a["seq"].as_u64(), b["seq"].as_u64()), (Some(1), Some(2)));
    assert_eq!(a["old"], serde_json::Value::Null);
    assert_eq!(
        (b["old"].as_str(), b["new"].as_str()),
        (Some(c1.to_hex().as_str()), Some(c2.to_hex().as_str()))
    );
    assert_eq!(b["ref"], "main");
    assert_eq!(b["repo"], "mono");
    assert_eq!(b["changeset"]["message"], "second");
    assert_eq!(b["changeset"]["author"], "Dev <dev@example.com>");
    assert_eq!(b["changeset"]["changes"], 1);
    assert!(
        b["changeset"].get("paths").is_none(),
        "paths are off unless asked for"
    );

    for r in &got {
        let sig = &r.headers["x-graftwood-signature"];
        assert!(verify(b"s3cret", &r.body, sig), "{sig}");
        assert!(!verify(b"wrong", &r.body, sig));
        assert_eq!(r.headers["content-type"], "application/json");
    }
    assert_eq!(got[0].headers["x-graftwood-delivery"], "mono/1");
    assert_eq!(got[1].headers["x-graftwood-event"], "ref.moved");
    running.stop();
}

#[test]
fn only_the_refs_asked_for_are_delivered_and_paths_only_when_enabled() {
    let server = Arc::new(InMemoryServer::in_memory());
    let rx = Receiver::start();
    let dir = tempfile::tempdir().unwrap();
    let mut h = hook(rx.url());
    h.refs = vec!["release/*".into()];
    h.paths = true;
    let running = start(Arc::clone(&server), h, dir.path(), sender(), fast()).unwrap();

    let c1 = commit(&server, None, "a.txt", "one");
    move_ref(&server, "main", c1); // not wanted
    move_ref(&server, "release/1", c1);
    let got = rx.wait_for(1);
    assert_eq!(got.len(), 1);
    assert_eq!(json(&got[0])["ref"], "release/1");
    assert_eq!(
        json(&got[0])["changeset"]["paths"],
        serde_json::json!(["a.txt"])
    );
    // The skipped update still moved the position on.
    let until = Instant::now() + Duration::from_secs(5);
    while running.stats.cursor.load(Ordering::SeqCst) < 2 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(running.stats.cursor.load(Ordering::SeqCst), 2);
    assert_eq!(running.stats.skipped.load(Ordering::SeqCst), 1);
    running.stop();
}

#[test]
fn a_failing_receiver_is_retried_and_later_updates_wait_for_the_earlier_one() {
    let server = Arc::new(InMemoryServer::in_memory());
    let rx = Receiver::start();
    *rx.script.lock().unwrap() = vec![500, 503, 200];
    let dir = tempfile::tempdir().unwrap();
    let running = start(
        Arc::clone(&server),
        hook(rx.url()),
        dir.path(),
        sender(),
        fast(),
    )
    .unwrap();

    let c1 = commit(&server, None, "a.txt", "one");
    move_ref(&server, "main", c1);
    let c2 = commit(&server, Some(c1), "a.txt", "two");
    move_ref(&server, "main", c2);

    let got = rx.wait_for(4);
    let seqs: Vec<u64> = got
        .iter()
        .map(|r| json(r)["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(
        seqs,
        [1, 1, 1, 2],
        "update 1 took three tries, and 2 came after"
    );
    let ids: Vec<&str> = got
        .iter()
        .map(|r| r.headers["x-graftwood-delivery"].as_str())
        .collect();
    assert_eq!(
        ids,
        ["mono/1", "mono/1", "mono/1", "mono/2"],
        "a retry has the same delivery ID"
    );
    assert_eq!(got[0].body, got[2].body, "and the same body");
    assert_eq!(running.stats.failed_attempts.load(Ordering::SeqCst), 2);
    running.stop();
}

#[test]
fn a_receiver_that_is_down_gets_everything_when_it_comes_back() {
    let server = Arc::new(InMemoryServer::in_memory());
    // Find a port, free it, and start the receiver there later.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let running = start(
        Arc::clone(&server),
        hook(format!("http://{port}/hook")),
        dir.path(),
        sender(),
        fast(),
    )
    .unwrap();
    let c1 = commit(&server, None, "a.txt", "one");
    move_ref(&server, "main", c1);
    let c2 = commit(&server, Some(c1), "a.txt", "two");
    move_ref(&server, "main", c2);
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        running.stats.failed_attempts.load(Ordering::SeqCst) >= 2,
        "it kept trying"
    );
    assert_eq!(running.stats.delivered.load(Ordering::SeqCst), 0);

    let rx = Receiver::start_on(&port.to_string());
    let got = rx.wait_for(2);
    let seqs: Vec<u64> = got
        .iter()
        .map(|r| json(r)["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, [1, 2]);
    running.stop();
}

#[test]
fn a_restart_resumes_where_it_stopped_and_a_new_hook_starts_from_now() {
    let server = Arc::new(InMemoryServer::in_memory());
    let c1 = commit(&server, None, "a.txt", "one");
    move_ref(&server, "main", c1); // before the hook exists: not delivered
    let rx = Receiver::start();
    let dir = tempfile::tempdir().unwrap();

    let running = start(
        Arc::clone(&server),
        hook(rx.url()),
        dir.path(),
        sender(),
        fast(),
    )
    .unwrap();
    let c2 = commit(&server, Some(c1), "a.txt", "two");
    move_ref(&server, "main", c2);
    assert_eq!(rx.wait_for(1).len(), 1);
    let until = Instant::now() + Duration::from_secs(5);
    while running.stats.cursor.load(Ordering::SeqCst) < 2 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    running.stop();

    // Updates while it is down.
    let c3 = commit(&server, Some(c2), "a.txt", "three");
    move_ref(&server, "main", c3);
    let c4 = commit(&server, Some(c3), "a.txt", "four");
    move_ref(&server, "main", c4);

    let running = start(
        Arc::clone(&server),
        hook(rx.url()),
        dir.path(),
        sender(),
        fast(),
    )
    .unwrap();
    let got = rx.wait_for(3);
    let seqs: Vec<u64> = got
        .iter()
        .map(|r| json(r)["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(
        seqs,
        [2, 3, 4],
        "nothing repeated and nothing missed: {seqs:?}"
    );
    running.stop();
}

#[test]
fn an_update_that_never_gets_through_is_set_aside_not_lost_and_delivery_goes_on() {
    let server = Arc::new(InMemoryServer::in_memory());
    let rx = Receiver::start();
    // The first update gets 400 every time within the patience allowed.
    *rx.script.lock().unwrap() = vec![400; 200];
    let dir = tempfile::tempdir().unwrap();
    let timing = Timing {
        give_up_after: Duration::from_millis(150),
        ..fast()
    };
    let running = start(
        Arc::clone(&server),
        hook(rx.url()),
        dir.path(),
        sender(),
        timing,
    )
    .unwrap();
    let c1 = commit(&server, None, "a.txt", "one");
    move_ref(&server, "main", c1);
    let until = Instant::now() + Duration::from_secs(10);
    while running.stats.dead.load(Ordering::SeqCst) == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(running.stats.dead.load(Ordering::SeqCst), 1);
    let dead = std::fs::read_to_string(dir.path().join("ci.dead")).unwrap();
    assert!(dead.contains("\"seq\":1") && dead.contains("400"), "{dead}");
    rx.script.lock().unwrap().clear();
    let c2 = commit(&server, Some(c1), "a.txt", "two");
    move_ref(&server, "main", c2);
    let until = Instant::now() + Duration::from_secs(10);
    while running.stats.delivered.load(Ordering::SeqCst) == 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        running.stats.delivered.load(Ordering::SeqCst),
        1,
        "the next update went through"
    );
    running.stop();
}

#[test]
fn a_redirect_is_not_followed_and_deliveries_without_a_secret_are_unsigned() {
    let server = Arc::new(InMemoryServer::in_memory());
    let rx = Receiver::start();
    *rx.script.lock().unwrap() = vec![302, 200];
    let dir = tempfile::tempdir().unwrap();
    let mut h = hook(rx.url());
    h.secret = None;
    let running = start(Arc::clone(&server), h, dir.path(), sender(), fast()).unwrap();
    let c1 = commit(&server, None, "a.txt", "one");
    move_ref(&server, "main", c1);
    let got = rx.wait_for(2);
    assert_eq!(
        got.len(),
        2,
        "a 302 counts as not delivered, and was retried here"
    );
    assert!(
        got.iter()
            .all(|r| !r.headers.contains_key("x-graftwood-signature"))
    );
    running.stop();
}
