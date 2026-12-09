//! `gw remote` and the one upstream, run as the binary with a config directory of its own:
//! set once, used by every command, recorded by a clone, moved safely, and never trusted
//! blindly from a working copy that came from elsewhere.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};

use graftwood_server::{Server, ServerConfig};

const BINARY: &str = env!("CARGO_BIN_EXE_gw");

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

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gwr-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// `gw` with its own config directory and no daemon, run in `cwd`.
fn gw(config: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(BINARY)
        .current_dir(cwd)
        .env("XDG_CONFIG_HOME", config)
        .env_remove("GRAFTWOOD_SERVER")
        .arg("--no-daemon")
        .args(args)
        .output()
        .unwrap()
}

fn out(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn err(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// A directory with `a.txt`, imported to `server`.
fn imported(config: &Path, name: &str, server: &str) -> PathBuf {
    let dir = scratch(name);
    fs::write(dir.join("a.txt"), "a").unwrap();
    let done = gw(config, &dir, &["--server", server, "import", "."]);
    assert!(done.status.success(), "{}", err(&done));
    dir
}

#[test]
fn a_user_remote_set_once_is_used_with_no_other_setting() {
    let (config, home) = (scratch("user-config"), scratch("user-home"));
    let origin = server();
    imported(&config, "user-src", &origin);
    assert!(out(&gw(&config, &home, &["remote"])).starts_with("no remote is set"));
    let set = gw(&config, &home, &["remote", "set", "--user", &origin]);
    assert!(set.status.success(), "{}", err(&set));
    assert_eq!(out(&gw(&config, &home, &["remote"])), format!("{origin}\n"));
    // `gw log` finds the server with no --server and no environment.
    let log = gw(&config, &home, &["log"]);
    assert!(log.status.success(), "{}", err(&log));
    assert_eq!(out(&log).lines().count(), 1);
    // `gw clone DEST` uses it too, and records it.
    let copy = scratch("user-clone").join("c");
    let cloned = gw(&config, &home, &["clone", copy.to_str().unwrap()]);
    assert!(cloned.status.success(), "{}", err(&cloned));
    assert_eq!(
        fs::read_to_string(copy.join(".gw/config")).unwrap(),
        format!("remote = {origin}\n")
    );
    // `gw remote check` asks the server.
    assert!(out(&gw(&config, &home, &["remote", "check"])).contains("graftwood-server"));
}

#[test]
fn a_remote_with_a_secret_is_refused_and_nothing_is_written() {
    let (config, home) = (scratch("secret-config"), scratch("secret-home"));
    let refused = gw(
        &config,
        &home,
        &["remote", "set", "--user", "https://me:pw@example.com"],
    );
    assert!(!refused.status.success());
    assert!(
        err(&refused).contains("cannot be the remote"),
        "{}",
        err(&refused)
    );
    assert!(!config.join("graftwood/config").exists());
    assert!(
        !gw(&config, &home, &["clone", "ftp://nope", "x"])
            .status
            .success()
    );
}

#[test]
fn a_clone_records_its_server_and_a_working_copy_from_before_gains_one() {
    let (config, home) = (scratch("rec-config"), scratch("rec-home"));
    let origin = server();
    imported(&config, "rec-src", &origin);
    let copy = scratch("rec-clone").join("c");
    let cloned = gw(&config, &home, &["clone", &origin, copy.to_str().unwrap()]);
    assert!(cloned.status.success(), "{}", err(&cloned));
    assert_eq!(out(&gw(&config, &copy, &["remote"])), format!("{origin}\n"));
    // A working copy made before this phase has a server only in `.gw/state`.
    fs::remove_file(copy.join(".gw/config")).unwrap();
    fs::write(copy.join("b.txt"), "b").unwrap();
    let committed = gw(&config, &copy, &["commit", "-m", "b"]);
    assert!(committed.status.success(), "{}", err(&committed));
    assert!(
        copy.join(".gw/config").exists(),
        "the first state write recorded the remote"
    );
}

#[test]
fn moving_to_a_server_with_another_history_stops_and_changes_nothing() {
    let (config, home) = (scratch("move-config"), scratch("move-home"));
    let (first, second) = (server(), server());
    imported(&config, "move-src-1", &first);
    imported(&config, "move-src-2", &second);
    let copy = scratch("move-clone").join("c");
    assert!(
        gw(&config, &home, &["clone", &first, copy.to_str().unwrap()])
            .status
            .success()
    );
    assert!(
        gw(&config, &copy, &["remote", "set", &second])
            .status
            .success()
    );
    fs::write(copy.join("b.txt"), "b").unwrap();
    let before = fs::read(copy.join(".gw/state")).unwrap();
    let stopped = gw(&config, &copy, &["commit", "-m", "b"]);
    assert!(!stopped.status.success());
    let message = err(&stopped);
    assert!(
        message.contains(&second) && message.contains(&first),
        "names both: {message}"
    );
    assert_eq!(
        fs::read(copy.join(".gw/state")).unwrap(),
        before,
        "the state is untouched"
    );
    // The other server's ref still has its one import.
    let log = gw(&config, &home, &["--server", &second, "log"]);
    assert_eq!(out(&log).lines().count(), 1);
}

#[test]
fn a_working_copy_whose_config_names_another_host_sends_it_only_the_base_question() {
    let (config, home) = (scratch("foreign-config"), scratch("foreign-home"));
    let origin = server();
    imported(&config, "foreign-src", &origin);
    let copy = scratch("foreign-clone").join("c");
    assert!(
        gw(&config, &home, &["clone", &origin, copy.to_str().unwrap()])
            .status
            .success()
    );

    // A host that knows nothing, and records what it is sent.
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let foreign = format!("http://{}", listener.local_addr().unwrap());
    let log = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            let mut length = 0;
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() > 2 {
                if first.is_empty() {
                    first = line.trim().to_owned();
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                line.clear();
            }
            std::io::copy(&mut reader.by_ref().take(length), &mut std::io::sink()).unwrap();
            log.lock().unwrap().push(first);
            let body = r#"{"code":"NotFound","message":"no such changeset"}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 404 X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    fs::write(copy.join(".gw/config"), format!("remote = {foreign}\n")).unwrap();
    fs::write(copy.join("secret.txt"), "private contents").unwrap();
    let stopped = gw(&config, &copy, &["commit", "-m", "x"]);
    assert!(!stopped.status.success());
    let requests = seen.lock().unwrap().clone();
    assert_eq!(requests.len(), 1, "nothing but the question: {requests:?}");
    assert!(
        requests[0].starts_with("GET /v1/changesets/"),
        "{requests:?}"
    );
}
