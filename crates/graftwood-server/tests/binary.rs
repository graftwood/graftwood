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
        if answers_health(std::net::TcpStream::connect(format!("127.0.0.1:{port}"))) {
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

/// Whether a connection, if it was made, answers `GET /healthz` with `ok` and is then closed,
/// so no idle connection is left to hold the server's graceful shutdown open.
fn answers_health<S: std::io::Read + std::io::Write>(stream: std::io::Result<S>) -> bool {
    let Ok(mut stream) = stream else {
        return false;
    };
    let request = "GET /healthz HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n";
    let mut text = String::new();
    stream.write_all(request.as_bytes()).is_ok()
        && stream.read_to_string(&mut text).is_ok()
        && text.ends_with("ok")
}

#[cfg(unix)]
#[test]
fn a_unix_socket_is_announced_and_served_until_sigterm() {
    use std::os::unix::fs::DirBuilderExt;
    let dir = std::env::temp_dir().join(format!("gwsb-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .unwrap();
    let socket = dir.join("s.sock");
    let mut child = Command::new(BINARY)
        .args(["--listen", &format!("unix:{}", socket.display())])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let first = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(
        first,
        format!("graftwood-server listening on unix:{}", socket.display())
    );
    let mut answered = false;
    for _ in 0..200 {
        if answers_health(std::os::unix::net::UnixStream::connect(&socket)) {
            answered = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(answered, "the server answers over its socket");
    assert!(
        Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    assert!(child.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn a_server_with_a_tokens_file_listens_anywhere_and_serves_only_the_token() {
    let dir = std::env::temp_dir().join(format!("gw-bin-tokens-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("tokens.json");
    let made = Command::new(BINARY)
        .args(["tokens", "create", "--file"])
        .arg(&file)
        .args(["--principal", "ci", "--scope", "read", "--expires", "1d"])
        .output()
        .unwrap();
    assert!(made.status.success(), "{made:?}");
    let token = String::from_utf8(made.stdout).unwrap().trim().to_owned();
    assert!(
        token.starts_with("gw1_"),
        "only the token on standard output: {token}"
    );

    let mut child = Command::new(BINARY)
        .args(["--listen", "0.0.0.0:0", "--tokens-file"])
        .arg(&file)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let first = lines.next().unwrap().unwrap();
    let second = lines.next().unwrap().unwrap();
    let port = first.rsplit(':').next().unwrap();
    let base = format!("http://127.0.0.1:{port}");
    for _ in 0..200 {
        if answers_health(std::net::TcpStream::connect(format!("127.0.0.1:{port}"))) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let refused = agent.get(&format!("{base}/v1/refs")).call().unwrap();
    let allowed = agent
        .get(&format!("{base}/v1/refs"))
        .header("authorization", format!("Bearer {token}"))
        .call()
        .unwrap();
    let _ = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status();
    let _ = child.wait();
    assert!(
        second.contains("requiring a token") && second.contains("not encrypted"),
        "{second}"
    );
    assert_eq!(refused.status().as_u16(), 401);
    assert_eq!(allowed.status().as_u16(), 200);

    // `tokens list` shows the token's id and never the token.
    let listed = Command::new(BINARY)
        .args(["tokens", "list", "--file"])
        .arg(&file)
        .output()
        .unwrap();
    let listing = String::from_utf8(listed.stdout).unwrap();
    assert!(
        listing.contains("ci") && !listing.contains(&token),
        "{listing}"
    );
}
