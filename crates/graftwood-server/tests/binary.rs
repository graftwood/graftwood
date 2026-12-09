//! Runs the `graftwood-server` binary the way an operator would.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::process::{Command, Stdio};

const BINARY: &str = env!("CARGO_BIN_EXE_graftwood-server");

#[cfg(unix)]
#[test]
fn serves_until_sigterm_then_exits_cleanly() {
    let mut child = Command::new(BINARY)
        .args(["--listen", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let base = line
        .trim()
        .strip_prefix("graftwood-server listening on ")
        .unwrap()
        .to_owned();

    let body = ureq::get(&format!("{base}/healthz"))
        .call()
        .unwrap()
        .body_mut()
        .read_to_string()
        .unwrap();
    assert_eq!(body, "ok");

    let killed = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    assert!(child.wait().unwrap().success());
}

#[test]
fn exits_with_failure_when_the_address_is_taken() {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = taken.local_addr().unwrap().to_string();

    let output = Command::new(BINARY)
        .args(["--listen", &addr])
        .output()
        .unwrap();

    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(stderr.starts_with(&format!("graftwood-server: cannot listen on {addr}: ")));
}

/// A free port, found by binding and letting go.
#[cfg(unix)]
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The server prints its address and a note about durability. A launcher that
/// closes the pipe after the first line, or before any, must not kill it: the
/// server is serving, and nobody reading its output is not a reason to stop.
/// Closing standard output before the server starts makes that deterministic.
#[cfg(unix)]
#[test]
fn keeps_serving_when_its_standard_output_is_closed() {
    let port = free_port();
    let mut child = Command::new(BINARY)
        .args(["--listen", &format!("127.0.0.1:{port}")])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());

    let url = format!("http://127.0.0.1:{port}/healthz");
    let mut answered = false;
    for _ in 0..200 {
        if let Ok(mut response) = ureq::get(&url).call() {
            answered = response.body_mut().read_to_string().unwrap() == "ok";
            break;
        }
        if child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert!(
        answered,
        "the server did not stay up with its stdout closed"
    );

    let killed = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    assert!(child.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn a_remote_address_is_refused_unless_asked_for_and_then_warns() {
    let refused = Command::new(BINARY)
        .args(["--listen", "0.0.0.0:0"])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8(refused.stderr)
            .unwrap()
            .contains("--allow-remote-clients")
    );

    let mut child = Command::new(BINARY)
        .args(["--listen", "0.0.0.0:0", "--allow-remote-clients"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let first = lines.next().unwrap().unwrap();
    let second = lines.next().unwrap().unwrap();
    // Wait until a request is answered, which means the serve loop, and with it the
    // signal handler, is running: a bound listener alone does not, and a process cut off
    // before its handler is installed exits without writing its coverage.
    let port = first.rsplit(':').next().unwrap();
    for _ in 0..200 {
        if ureq::get(&format!("http://127.0.0.1:{port}/healthz"))
            .call()
            .is_ok()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let _ = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    let _ = child.wait();
    assert!(
        first.starts_with("graftwood-server listening on http://"),
        "{first}"
    );
    assert!(second.contains("nothing identifies callers"), "{second}");
}
