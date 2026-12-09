//! Runs the `graftwood-cache` binary the way an operator would.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::process::{Command, Stdio};

const BINARY: &str = env!("CARGO_BIN_EXE_graftwood-cache");

#[test]
fn serves_until_sigterm_then_exits_cleanly() {
    let mut child = Command::new(BINARY)
        .args([
            "--listen",
            "127.0.0.1:0",
            "--upstream",
            "http://127.0.0.1:1",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let first = lines.next().unwrap().unwrap();
    let base = first.strip_prefix("graftwood-cache listening on ").unwrap();
    let second = lines.next().unwrap().unwrap();
    assert_eq!(second, "graftwood-cache: fetching from http://127.0.0.1:1");
    let body = ureq::get(&format!("{base}/healthz"))
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap();
    assert_eq!(body, "ok");
    assert!(
        Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    assert!(child.wait().unwrap().success());
}

#[test]
fn a_unix_socket_is_announced_and_a_taken_address_fails() {
    let dir = std::env::temp_dir().join(format!("gwcb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .unwrap();
    }
    let socket = dir.join("c.sock");
    let mut child = Command::new(BINARY)
        .args([
            "--listen",
            &format!("unix:{}", socket.display()),
            "--upstream",
            "http://127.0.0.1:1",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let first = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .next()
        .unwrap()
        .unwrap();
    // Wait until a request is answered, which means the serve loop, and with it the
    // signal handler, is running, so the process exits normally and writes its coverage.
    for _ in 0..200 {
        if answers_health(&socket) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    let _ = child.wait();
    assert_eq!(
        first,
        format!("graftwood-cache listening on unix:{}", socket.display())
    );

    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let output = Command::new(BINARY)
        .args(["--listen", &taken.local_addr().unwrap().to_string()])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .starts_with("graftwood-cache: ")
    );
}

/// Whether the cache on `socket` answers `GET /healthz` with `ok`.
fn answers_health(socket: &std::path::Path) -> bool {
    use std::io::{Read, Write};
    let Ok(mut stream) = std::os::unix::net::UnixStream::connect(socket) else {
        return false;
    };
    let request = "GET /healthz HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n";
    let mut text = String::new();
    stream.write_all(request.as_bytes()).is_ok()
        && stream.read_to_string(&mut text).is_ok()
        && text.ends_with("ok")
}
