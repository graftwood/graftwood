//! Two working copies edit different lines of one file and both commit: the second commit merges by
//! line, its working copy holds both edits and is clean, `gw show` says the file was merged, and an
//! edit to the same line still reports the conflict.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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
    let dir = std::env::temp_dir().join(format!("gwm-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn gw(cwd: &Path, base: &str, args: &[&str]) -> Output {
    Command::new(BINARY)
        .current_dir(cwd)
        .env("XDG_CONFIG_HOME", cwd)
        .env_remove("GRAFTWOOD_SERVER")
        .arg("--no-daemon")
        .arg("--server")
        .arg(base)
        .args(args)
        .output()
        .unwrap()
}

fn out(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

/// A repository with `f.txt` of six lines, and two working copies of it.
fn two_copies(name: &str) -> (String, PathBuf, PathBuf) {
    let base = server();
    let dir = scratch(name);
    let source = dir.join("source");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("f.txt"), "a\nb\nc\nd\ne\nf\n").unwrap();
    assert!(gw(&source, &base, &["import", "."]).status.success());
    let (one, two) = (dir.join("one"), dir.join("two"));
    for copy in [&one, &two] {
        assert!(
            gw(&dir, &base, &["clone", copy.to_str().unwrap()])
                .status
                .success()
        );
    }
    (base, one, two)
}

#[test]
fn a_second_commit_to_another_part_of_a_file_merges_and_is_shown_as_merged() {
    let (base, one, two) = two_copies("disjoint");
    fs::write(one.join("f.txt"), "A\nb\nc\nd\ne\nf\n").unwrap();
    fs::write(two.join("f.txt"), "a\nb\nc\nd\ne\nF\n").unwrap();
    assert!(gw(&one, &base, &["commit", "-m", "first"]).status.success());
    let second = gw(&two, &base, &["commit", "-m", "second"]);
    assert!(second.status.success(), "{second:?}");

    assert_eq!(
        fs::read_to_string(two.join("f.txt")).unwrap(),
        "A\nb\nc\nd\ne\nF\n",
        "the working copy holds both edits"
    );
    assert_eq!(out(&gw(&two, &base, &["status"])), "", "and is clean");
    let shown = out(&gw(&two, &base, &["show", "main"]));
    assert!(shown.contains("meta merged: f.txt"), "{shown}");
    let blame = out(&gw(&two, &base, &["blame", "f.txt"]));
    assert_eq!(blame.lines().count(), 6, "{blame}");
}

#[test]
fn a_second_commit_to_the_same_line_still_conflicts() {
    let (base, one, two) = two_copies("overlap");
    fs::write(one.join("f.txt"), "X\nb\nc\nd\ne\nf\n").unwrap();
    fs::write(two.join("f.txt"), "Y\nb\nc\nd\ne\nf\n").unwrap();
    assert!(gw(&one, &base, &["commit", "-m", "first"]).status.success());
    let second = gw(&two, &base, &["commit", "-m", "second"]);
    assert!(!second.status.success());
    assert!(
        String::from_utf8_lossy(&second.stderr).contains("f.txt"),
        "{second:?}"
    );
    assert_eq!(
        fs::read_to_string(two.join("f.txt")).unwrap(),
        "Y\nb\nc\nd\ne\nf\n",
        "a conflict leaves the working copy as it was"
    );
}
