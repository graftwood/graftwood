//! The network tiers end to end: `gw` through a daemon through a regional cache to a
//! server, with every request each tier receives recorded.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use clap::Parser;
use graftwood::{Cli, run};
use graftwood_cache::{Cache, CacheConfig};
use graftwood_daemon::{Daemon, DaemonConfig};
use graftwood_listen::Listen;
use graftwood_server::{Server, ServerConfig};

/// Every `METHOD path` a recorder forwarded.
type Seen = Arc<Mutex<Vec<String>>>;

/// A real server on a free port: its base URL.
fn server() -> String {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = Server::bind(&ServerConfig::new("127.0.0.1:0".parse().unwrap()))
                .await
                .unwrap();
            sender.send(server.local_addr()).unwrap();
            server.serve(std::future::pending()).await.unwrap();
        });
    });
    format!("http://{}", receiver.recv().unwrap())
}

/// A forwarder in front of `target` that records each request it relays.
fn recorder(target: &str) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let (target, log) = (
        target.trim_start_matches("http://").to_owned(),
        Arc::clone(&seen),
    );
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let (target, log) = (target.clone(), Arc::clone(&log));
            let client = client.unwrap();
            std::thread::spawn(move || relay(client, &target, &log));
        }
    });
    (url, seen)
}

fn relay(client: TcpStream, target: &str, log: &Seen) {
    let mut reader = BufReader::new(client.try_clone().unwrap());
    let mut head = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 {
            return;
        }
        if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = v.trim().parse::<usize>().unwrap();
        }
        let done = line == "\r\n";
        if !line.to_ascii_lowercase().starts_with("connection:") {
            head.push_str(&line);
        }
        if done {
            break;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let request_line = head.lines().next().unwrap().to_owned();
    let mut words = request_line.split(' ');
    log.lock().unwrap().push(format!(
        "{} {}",
        words.next().unwrap(),
        words.next().unwrap()
    ));
    let mut upstream = TcpStream::connect(target).unwrap();
    let head = head.replacen("\r\n\r\n", "\r\nconnection: close\r\n\r\n", 1);
    upstream.write_all(head.as_bytes()).unwrap();
    upstream.write_all(&body).unwrap();
    let mut answer = Vec::new();
    upstream.read_to_end(&mut answer).unwrap();
    let mut client = client;
    client.write_all(&answer).unwrap();
}

/// A cache in front of `upstream`: its URL.
fn cache(upstream: &str) -> String {
    let (sender, receiver) = std::sync::mpsc::channel();
    let config = CacheConfig::new(Listen::Tcp("127.0.0.1:0".parse().unwrap()), upstream);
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

/// A daemon (its own store) in front of `upstream`, sending object reads to `cache`.
fn daemon(name: &str, upstream: &str, cache: Option<&str>) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gwt-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let socket = dir.join("d.sock");
    let mut config = DaemonConfig::new(&socket, upstream);
    config.cache = cache.map(str::to_owned);
    let (ready, bound) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let daemon = Daemon::bind(&config).unwrap();
            ready.send(()).unwrap();
            daemon.serve(std::future::pending()).await.unwrap();
        });
    });
    bound.recv().unwrap();
    socket
}

fn gw(args: &[&str]) -> String {
    let cli = Cli::try_parse_from(std::iter::once("gw").chain(args.iter().copied())).unwrap();
    let mut out = Vec::new();
    run(&cli, &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gwt-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn tree(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            if name == ".gw" {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else {
                files.push((name, fs::read(&path).unwrap()));
            }
        }
    }
    files.sort();
    files
}

/// A repository of a few directories on a real server, imported directly.
fn publish(server: &str, name: &str) {
    let src = scratch(&format!("src-{name}"));
    for (path, text) in [
        ("a/one.txt", "one"),
        ("a/two.txt", "two"),
        ("b/three.txt", "three"),
        ("b/deep/four.txt", "four"),
        ("top.txt", "top"),
    ] {
        let full = src.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }
    gw(&[
        "--server",
        server,
        "--no-daemon",
        "import",
        src.to_str().unwrap(),
    ]);
}

fn objects_posts(seen: &Seen) -> usize {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|r| *r == "POST /v1/objects")
        .count()
}

#[test]
fn a_daemon_sends_object_reads_to_the_cache_and_everything_else_to_the_server() {
    let origin = server();
    publish(&origin, "split");
    let (via_daemon, daemon_saw) = recorder(&origin);
    let (via_cache, cache_saw) = recorder(&origin);
    let c = cache(&via_cache);
    let (c_url, c_saw) = recorder(&c);
    let socket = daemon("split", &via_daemon, Some(&c_url));

    let dest = scratch("split-clone");
    gw(&[
        "--server",
        &via_daemon,
        "--daemon",
        socket.to_str().unwrap(),
        "clone",
        dest.to_str().unwrap(),
    ]);
    assert!(dest.join("top.txt").exists());

    let daemon_saw = daemon_saw.lock().unwrap().clone();
    assert!(
        !daemon_saw.iter().any(|r| r == "POST /v1/objects"),
        "the daemon never asked the server for objects: {daemon_saw:?}"
    );
    assert!(
        daemon_saw.iter().any(|r| r.starts_with("GET /v1/refs/")),
        "refs go to the server: {daemon_saw:?}"
    );
    assert!(objects_posts(&c_saw) > 0, "objects went to the cache");
    assert!(
        c_saw
            .lock()
            .unwrap()
            .iter()
            .all(|r| r == "POST /v1/objects"),
        "and only objects: {:?}",
        c_saw.lock().unwrap()
    );
    assert!(
        objects_posts(&cache_saw) > 0,
        "the cache asked the server for what it lacked"
    );
}

#[test]
fn eight_daemons_in_front_of_one_cache_fetch_each_object_from_the_server_once() {
    let origin = server();
    publish(&origin, "eight");
    let (via_cache, cache_saw) = recorder(&origin);
    let c = cache(&via_cache);
    let mut reference: Option<Vec<(String, Vec<u8>)>> = None;
    let mut after_first = 0;
    for n in 0..8 {
        let socket = daemon(&format!("eight-{n}"), &origin, Some(&c));
        let dest = scratch(&format!("eight-clone-{n}"));
        gw(&[
            "--server",
            &origin,
            "--daemon",
            socket.to_str().unwrap(),
            "clone",
            dest.to_str().unwrap(),
        ]);
        let files = tree(&dest);
        assert_eq!(
            *reference.get_or_insert_with(|| files.clone()),
            files,
            "clone {n} is byte for byte the same"
        );
        if n == 0 {
            after_first = objects_posts(&cache_saw);
            assert!(after_first > 0);
        }
    }
    assert_eq!(
        objects_posts(&cache_saw),
        after_first,
        "the other seven clones were served from the cache, not the server"
    );
}

#[test]
fn a_daemon_whose_cache_is_down_fails_the_read_and_never_asks_the_server_for_objects() {
    let origin = server();
    publish(&origin, "cache-down");
    let (via, seen) = recorder(&origin);
    // Nothing listens here, as when a regional cache is stopped.
    let dead = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_url = format!("http://{}", dead.local_addr().unwrap());
    drop(dead);
    let socket = daemon("cache-down", &via, Some(&dead_url));

    let dest = scratch("cache-down-clone");
    let cli = Cli::try_parse_from([
        "gw",
        "--server",
        &via,
        "--daemon",
        socket.to_str().unwrap(),
        "clone",
        dest.to_str().unwrap(),
    ])
    .unwrap();
    let error = run(&cli, &mut Vec::new()).unwrap_err();
    assert!(
        matches!(&error, graftwood::Error::Server { code, .. } if code == "Unavailable")
            || matches!(&error, graftwood::Error::Request { .. }),
        "{error}"
    );
    assert_eq!(
        objects_posts(&seen),
        0,
        "a cache that is down is retried, never bypassed: {:?}",
        seen.lock().unwrap()
    );
    assert!(!dest.join("top.txt").exists(), "nothing was written");
}
