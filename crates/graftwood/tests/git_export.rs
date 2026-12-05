//! `gw git export`, run as the binary, against a real server and real git
//! repositories: the acceptance test for phase 7 from a user's side.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use graftwood_server::{Server, ServerConfig};

const BINARY: &str = env!("CARGO_BIN_EXE_gw");

/// A real server on a free port: its base URL.
fn server() -> String {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let server = Server::bind(&ServerConfig::new("127.0.0.1:0".parse().unwrap()))
                .await
                .unwrap();
            sender.send(server.local_addr()).unwrap();
            server.serve(std::future::pending()).await.unwrap();
        });
    });
    format!("http://{}", receiver.recv().unwrap())
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Ada Author")
        .env("GIT_AUTHOR_EMAIL", "ada@example.com")
        .env("GIT_COMMITTER_NAME", "Cy Committer")
        .env("GIT_COMMITTER_EMAIL", "cy@example.com")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gw-gitexport-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A repository with two commits.
fn repository(name: &str) -> PathBuf {
    let dir = scratch(name);
    git(&dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("a.txt"), b"a\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "first"]);
    std::fs::write(dir.join("b.txt"), b"b\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "second"]);
    dir
}

fn gw(server: &str, args: &[&str]) -> Output {
    Command::new(BINARY)
        .args(["--server", server, "--no-daemon", "git"])
        .args(args)
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

/// Imports `repo` into the ref `git/main` and returns the server.
fn imported(name: &str) -> (String, PathBuf) {
    let server = server();
    let repo = repository(name);
    let out = gw(
        &server,
        &["import", repo.to_str().unwrap(), "--ref", "main"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    (server, repo)
}

#[test]
fn a_history_is_exported_into_a_new_repository_with_the_original_ids() {
    let (server, repo) = imported("roundtrip");
    let target = scratch("roundtrip-target").join("mirror.git");
    let path = target.to_str().unwrap();
    let out = gw(&server, &["export", path, "--init"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(
        text.starts_with("exported 2 changesets: 2 built, 0 reused to graftwood/main, now at "),
        "{text}"
    );
    assert_eq!(
        git(&target, &["rev-parse", "refs/heads/graftwood/main"]),
        git(&repo, &["rev-parse", "main"]),
        "the same commit ids"
    );
    git(&target, &["fsck", "--strict", "--no-dangling"]);
    assert_eq!(
        git(
            &target,
            &["log", "--first-parent", "--format=%s", "graftwood/main"]
        ),
        "second\nfirst"
    );
    assert!(
        git(
            &target,
            &[
                "log",
                "--format=%N",
                "-n1",
                "--notes=graftwood",
                "graftwood/main"
            ]
        )
        .contains("changeset ")
    );
}

#[test]
fn exporting_into_the_source_reuses_its_commits_and_a_second_run_is_up_to_date() {
    let (server, repo) = imported("reuse");
    let path = repo.to_str().unwrap();
    let out = gw(&server, &["export", path]);
    assert!(out.status.success(), "{}", stderr(&out));
    assert!(
        stdout(&out).starts_with("exported 2 changesets: 0 built, 2 reused to graftwood/main"),
        "{}",
        stdout(&out)
    );
    let again = gw(&server, &["export", path]);
    assert!(again.status.success());
    assert!(
        stdout(&again).starts_with("graftwood/main is up to date with main at "),
        "{}",
        stdout(&again)
    );
}

#[test]
fn dry_run_and_verify_and_a_named_branch() {
    let (server, repo) = imported("flags");
    let target = scratch("flags-target");
    git(&target, &["init", "-q", "--bare"]);
    let path = target.to_str().unwrap();
    let dry = gw(
        &server,
        &["export", path, "--dry-run", "--branch", "mirror"],
    );
    assert!(dry.status.success(), "{}", stderr(&dry));
    assert_eq!(
        stdout(&dry),
        "would export 2 changesets: 2 built, 0 reused to mirror\n"
    );
    assert_eq!(git(&target, &["for-each-ref"]), "");
    let verified = gw(&server, &["export", path, "--verify", "--branch", "mirror"]);
    assert!(verified.status.success(), "{}", stderr(&verified));
    assert_eq!(
        git(&target, &["rev-parse", "mirror"]),
        git(&repo, &["rev-parse", "main"])
    );
}

#[test]
fn errors_say_what_is_wrong() {
    let (server, _) = imported("errors");
    let target = scratch("errors-target");
    let missing = gw(
        &server,
        &["export", target.to_str().unwrap(), "--ref", "nowhere"],
    );
    assert!(!missing.status.success());
    assert!(
        stderr(&missing).starts_with("gw: git rev-parse --git-dir failed: "),
        "{}",
        stderr(&missing)
    );
    git(&target, &["init", "-q", "--bare"]);
    let no_ref = gw(
        &server,
        &["export", target.to_str().unwrap(), "--ref", "nowhere"],
    );
    assert_eq!(stderr(&no_ref), "gw: ref nowhere does not exist\n");
    let bad_prefix = gw(
        &server,
        &["export", target.to_str().unwrap(), "--paths", "a/../b"],
    );
    assert!(!bad_prefix.status.success());
    assert_eq!(git(&target, &["for-each-ref"]), "");
}
