//! The cache against a scripted upstream: it serves objects, fetches each once, refuses
//! every other route, never keeps or returns an object that does not hash to its id,
//! bounds its upstream, and forgets everything on a restart without losing correctness.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use graftwood_cache::{Cache, CacheConfig};
use graftwood_core::{FetchObjects, FrameWriter, ObjectId, ObjectKind, object_id};
use graftwood_listen::Listen;

/// What the scripted upstream does.
#[derive(Clone, Default)]
struct Script {
    /// The objects it holds, by id.
    objects: Arc<Mutex<HashMap<ObjectId, Vec<u8>>>>,
    /// How many `POST /v1/objects` it has answered.
    requests: Arc<AtomicUsize>,
    /// Answer every id with these bytes instead, as a hostile server would.
    forge: Option<Vec<u8>>,
    /// Wait this long before answering.
    delay: Duration,
}

impl Script {
    fn with(texts: &[&str]) -> (Self, Vec<ObjectId>) {
        let script = Self::default();
        let mut ids = Vec::new();
        for text in texts {
            let id = object_id(ObjectKind::Blob, text.as_bytes());
            script
                .objects
                .lock()
                .unwrap()
                .insert(id, text.as_bytes().to_vec());
            ids.push(id);
        }
        (script, ids)
    }

    fn requests(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }
}

/// Serves `script` as a server's object route, and returns its URL.
fn upstream(script: Script) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let script = script.clone();
            let mut stream = stream.unwrap();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                let mut length = 0;
                while reader.read_line(&mut line).unwrap() > 2 {
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = v.trim().parse().unwrap();
                    }
                    line.clear();
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let request: FetchObjects = serde_json::from_slice(&body).unwrap();
                script.requests.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(script.delay);
                let mut frames = FrameWriter::new();
                for id in &request.ids {
                    let held = script.objects.lock().unwrap().get(id).cloned();
                    if let Some(bytes) = script.forge.clone().or(held) {
                        frames.push(*id, &bytes);
                    }
                }
                let frames = frames.finish();
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/octet-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    frames.len()
                );
                let _ = stream.write_all(&frames);
            });
        }
    });
    url
}

/// Starts a cache over `upstream` and returns its URL.
fn cache(config: CacheConfig) -> String {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let cache = Cache::bind(&config).await.unwrap();
                sender.send(cache.local_addr()).unwrap();
                cache.serve(std::future::pending()).await.unwrap();
            });
    });
    format!("http://{}", receiver.recv().unwrap())
}

fn config(upstream: &str) -> CacheConfig {
    CacheConfig::new(Listen::Tcp("127.0.0.1:0".parse().unwrap()), upstream)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into()
}

/// `POST /v1/objects` for `ids`: the status and body.
fn fetch(base: &str, ids: &[ObjectId]) -> (u16, Vec<u8>) {
    let mut response = agent()
        .post(&format!("{base}/v1/objects"))
        .send_json(FetchObjects::new(ids.to_vec()))
        .unwrap();
    (
        response.status().as_u16(),
        response.body_mut().read_to_vec().unwrap(),
    )
}

fn frames_of(ids: &[ObjectId], texts: &[&str]) -> Vec<u8> {
    let mut frames = FrameWriter::new();
    for (id, text) in ids.iter().zip(texts) {
        frames.push(*id, text.as_bytes());
    }
    frames.finish()
}

#[test]
fn objects_come_from_the_upstream_once_and_then_from_memory() {
    let (script, ids) = Script::with(&["one", "two"]);
    let server = upstream(script.clone());
    let base = cache(config(&server));
    let first = fetch(&base, &ids);
    assert_eq!(first, (200, frames_of(&ids, &["one", "two"])));
    assert_eq!(script.requests(), 1);
    let second = fetch(&base, &ids);
    assert_eq!(second, first, "the same bytes");
    assert_eq!(script.requests(), 1, "and the upstream was not asked again");
}

#[test]
fn eight_clients_asking_at_once_cost_the_upstream_one_fetch() {
    let (mut script, ids) = Script::with(&["shared"]);
    script.delay = Duration::from_millis(300);
    let server = upstream(script.clone());
    let base = cache(config(&server));
    let asks: Vec<_> = (0..8)
        .map(|_| {
            let (base, ids) = (base.clone(), ids.clone());
            std::thread::spawn(move || fetch(&base, &ids))
        })
        .collect();
    for ask in asks {
        assert_eq!(ask.join().unwrap(), (200, frames_of(&ids, &["shared"])));
    }
    assert_eq!(script.requests(), 1);
}

#[test]
fn every_route_but_the_object_read_is_refused_with_a_404() {
    let (script, _) = Script::with(&[]);
    let base = cache(config(&upstream(script.clone())));
    for (method, path) in [
        ("GET", "/v1/version"),
        ("GET", "/v1/refs/main"),
        ("POST", "/v1/changesets"),
        ("POST", "/v1/blobs"),
        ("POST", "/v1/land"),
        ("GET", "/v1/log"),
    ] {
        let url = format!("{base}{path}");
        let mut response = if method == "GET" {
            agent().get(&url).call().unwrap()
        } else {
            agent().post(&url).send("{}").unwrap()
        };
        assert_eq!(response.status().as_u16(), 404, "{method} {path}");
        let body: serde_json::Value = response.body_mut().read_json().unwrap();
        assert_eq!(body["code"], "NotFound");
    }
    assert_eq!(script.requests(), 0, "nothing was forwarded");
    let mut health = agent().get(&format!("{base}/healthz")).call().unwrap();
    assert_eq!(health.body_mut().read_to_string().unwrap(), "ok");
}

#[test]
fn an_object_that_does_not_hash_to_its_id_is_neither_kept_nor_returned() {
    let (mut script, ids) = Script::with(&["real"]);
    script.forge = Some(b"forged".to_vec());
    let server = upstream(script.clone());
    let base = cache(config(&server));
    let (status, body) = fetch(&base, &ids);
    assert_eq!(status, 502);
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["code"], "CorruptObject");
    let (status, _) = fetch(&base, &ids);
    assert_eq!(status, 502, "still refused: nothing forged was kept");
    assert_eq!(script.requests(), 2, "each ask went upstream again");
}

#[test]
fn a_cache_at_its_upstream_bound_answers_unavailable_and_nothing_was_forwarded() {
    let (mut script, ids) = Script::with(&["a", "b"]);
    script.delay = Duration::from_millis(400);
    let server = upstream(script.clone());
    let mut busy = config(&server);
    busy.upstream_concurrency = 1;
    busy.upstream_queue = 0;
    let base = cache(busy);
    let holder = {
        let (base, id) = (base.clone(), ids[0]);
        std::thread::spawn(move || fetch(&base, &[id]))
    };
    std::thread::sleep(Duration::from_millis(100));
    let (status, body) = fetch(&base, &[ids[1]]);
    assert_eq!(status, 503);
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        (body["code"].as_str(), body["processed"].as_bool()),
        (Some("Unavailable"), Some(false))
    );
    assert_eq!(holder.join().unwrap().0, 200);
    assert_eq!(
        script.requests(),
        1,
        "the refused request never reached the upstream"
    );
}

#[test]
fn a_restarted_cache_serves_the_same_bytes_and_asks_again() {
    let (script, ids) = Script::with(&["durable? no"]);
    let server = upstream(script.clone());
    let first = fetch(&cache(config(&server)), &ids);
    assert_eq!(script.requests(), 1);
    let again = fetch(&cache(config(&server)), &ids);
    assert_eq!(again, first, "byte for byte");
    assert_eq!(script.requests(), 2, "a new cache starts empty");
}

#[test]
fn a_cache_on_a_unix_socket_answers_and_a_remote_address_needs_its_flag() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("gwk-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = dir.join("c.sock");
    let (script, _) = Script::with(&[]);
    let server = upstream(script);
    let (sender, receiver) = std::sync::mpsc::channel();
    let path = socket.clone();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let config = CacheConfig::new(Listen::Unix(path), server);
                let cache = Cache::bind(&config).await.unwrap();
                sender.send(()).unwrap();
                cache.serve(std::future::pending()).await.unwrap();
            });
    });
    receiver.recv().unwrap();
    let mut stream = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    write!(
        stream,
        "GET /healthz HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n"
    )
    .unwrap();
    let mut text = String::new();
    stream.read_to_string(&mut text).unwrap();
    assert!(text.ends_with("ok"), "{text}");
    assert_eq!(
        std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let remote = CacheConfig::new(
        Listen::Tcp("0.0.0.0:0".parse().unwrap()),
        "http://127.0.0.1:1",
    );
    let error = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(Cache::bind(&remote))
        .unwrap_err();
    assert!(
        error.to_string().contains("--allow-remote-clients"),
        "{error}"
    );
}
