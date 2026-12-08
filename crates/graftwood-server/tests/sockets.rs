//! The server binary on Unix sockets and on non-loopback addresses: a socket is private
//! and only the user's, two servers share a machine with a socket each, a TCP and a
//! socket listener serve at once, and nothing listens for other machines without a flag.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg(unix)]

#[expect(
    dead_code,
    reason = "this file uses a few of the helpers the durable tests share"
)]
mod common;

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use common::try_start;

/// A fresh directory only its owner can enter.
fn private(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gws-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

/// `GET path` over the socket at `socket`, as `(status line, body)`.
fn get(socket: &Path, path: &str) -> (String, String) {
    let mut stream = UnixStream::connect(socket).unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n"
    )
    .unwrap();
    let mut text = String::new();
    stream.read_to_string(&mut text).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    (head.lines().next().unwrap().to_owned(), body.to_owned())
}

#[test]
fn a_server_on_a_unix_socket_answers_and_the_socket_is_private() {
    let dir = private("one");
    let socket = dir.join("a.sock");
    let arg = format!("unix:{}", socket.display());
    let server = try_start(&["--listen", &arg]).unwrap();
    assert_eq!(server.base, arg);
    assert_eq!(
        get(&socket, "/healthz"),
        ("HTTP/1.1 200 OK".to_owned(), "ok".to_owned())
    );
    let mode = fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

#[test]
fn two_servers_run_at_once_each_on_its_own_socket_and_data_directory() {
    let dir = private("two");
    let (a, b) = (dir.join("a.sock"), dir.join("b.sock"));
    let (data_a, data_b) = (dir.join("data-a"), dir.join("data-b"));
    let args = |socket: &Path, data: &Path| {
        vec![
            "--listen".to_owned(),
            format!("unix:{}", socket.display()),
            "--data-dir".to_owned(),
            data.display().to_string(),
        ]
    };
    let one: Vec<String> = args(&a, &data_a);
    let two: Vec<String> = args(&b, &data_b);
    let first = try_start(&one.iter().map(String::as_str).collect::<Vec<_>>()).unwrap();
    let second = try_start(&two.iter().map(String::as_str).collect::<Vec<_>>()).unwrap();
    assert_eq!(get(&a, "/healthz").1, "ok");
    assert_eq!(get(&b, "/healthz").1, "ok");
    drop((first, second));
}

#[test]
fn a_socket_and_a_tcp_address_serve_together() {
    let dir = private("both");
    let socket = dir.join("a.sock");
    let arg = format!("unix:{}", socket.display());
    let server = try_start(&["--listen", &arg, "--listen", "127.0.0.1:0"]).unwrap();
    // The first line names the TCP address when there is one, as scripts read it.
    assert!(
        server.base.starts_with("http://127.0.0.1:"),
        "{}",
        server.base
    );
    assert_eq!(get(&socket, "/healthz").1, "ok");
}

#[test]
fn a_live_socket_is_not_taken_and_a_stale_one_is_replaced() {
    let dir = private("stale");
    let socket = dir.join("a.sock");
    let arg = format!("unix:{}", socket.display());
    let first = try_start(&["--listen", &arg]).unwrap();
    assert!(
        try_start(&["--listen", &arg]).is_none(),
        "a live socket is refused"
    );
    assert_eq!(
        get(&socket, "/healthz").1,
        "ok",
        "and the first server is undisturbed"
    );
    drop(first);
    assert!(socket.exists(), "a killed server leaves its socket file");
    let again = try_start(&["--listen", &arg]).unwrap();
    assert_eq!(get(&socket, "/healthz").1, "ok");
    drop(again);
}

#[test]
fn a_socket_directory_that_is_a_symlink_or_open_to_others_is_refused() {
    let dir = private("bad");
    let real = dir.join("real");
    fs::create_dir(&real).unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o700)).unwrap();
    let link = dir.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let through_link = format!("unix:{}", link.join("a.sock").display());
    assert!(try_start(&["--listen", &through_link]).is_none());
    assert!(
        !real.join("a.sock").exists(),
        "nothing was bound through the link"
    );

    let open = dir.join("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o755)).unwrap();
    let in_open = format!("unix:{}", open.join("a.sock").display());
    assert!(try_start(&["--listen", &in_open]).is_none());
}

#[test]
fn nothing_listens_for_other_machines_without_the_flag_that_says_so() {
    assert!(
        try_start(&["--listen", "0.0.0.0:0"]).is_none(),
        "a non-loopback address is refused"
    );
    let mut allowed = try_start(&["--listen", "0.0.0.0:0", "--allow-remote-clients"]).unwrap();
    assert!(allowed.next_line().contains("listening for other machines"));
    // Loopback needs no flag.
    assert!(try_start(&["--listen", "127.0.0.1:0"]).is_some());
}
