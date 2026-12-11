//! `gw --json` as the binary: one JSON line on standard output on success, and one JSON object
//! on standard error on failure, with the exit status a script reads.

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
    let dir = std::env::temp_dir().join(format!("gwj-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn gw(cwd: &Path, args: &[&str]) -> Output {
    Command::new(BINARY)
        .current_dir(cwd)
        .env("XDG_CONFIG_HOME", cwd)
        .env_remove("GRAFTWOOD_SERVER")
        .arg("--no-daemon")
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

#[test]
fn a_success_prints_one_json_line_and_nothing_on_standard_error() {
    let base = server();
    let dir = scratch("ok");
    fs::write(dir.join("a.txt"), "a").unwrap();
    assert!(
        gw(&dir, &["--server", &base, "import", "."])
            .status
            .success()
    );
    fs::write(dir.join("a.txt"), "b").unwrap();
    let output = gw(&dir, &["--json", "status"]);
    assert!(output.status.success());
    assert_eq!(stderr(&output), "");
    let text = stdout(&output);
    assert_eq!(text.lines().count(), 1);
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        value,
        serde_json::json!({ "changes": [{ "path": "a.txt", "change": "modified" }] })
    );
    // Without the flag the text is what it always was.
    assert_eq!(stdout(&gw(&dir, &["status"])), "M a.txt\n");
}

#[test]
fn a_failure_exits_nonzero_with_one_json_object_on_standard_error_and_nothing_on_standard_output() {
    let base = server();
    let dir = scratch("fail");
    fs::write(dir.join("a.txt"), "a").unwrap();
    assert!(
        gw(&dir, &["--server", &base, "import", "."])
            .status
            .success()
    );
    let output = gw(&dir, &["--json", "commit", "-m", "nothing"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    let text = stderr(&output);
    assert_eq!(text.lines().count(), 1, "{text}");
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(value["error"]["code"], "NothingToCommit");
    assert_eq!(value["error"]["message"], "nothing to commit");
    // Without the flag the failure is the line it always was.
    let plain = gw(&dir, &["commit", "-m", "nothing"]);
    assert_eq!(stderr(&plain), "gw: nothing to commit\n");
}

#[test]
fn a_command_that_has_no_json_form_says_so_in_json_and_does_nothing() {
    let dir = scratch("unsupported");
    let output = gw(&dir, &["--json", "skill", "print"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    let value: serde_json::Value = serde_json::from_str(&stderr(&output)).unwrap();
    assert_eq!(value["error"]["code"], "JsonUnsupported");
}

#[test]
fn remote_prints_where_gw_would_look_and_set_says_where_it_wrote() {
    let base = server();
    let dir = scratch("remote");
    let value = |args: &[&str]| -> serde_json::Value {
        let output = gw(&dir, args);
        assert!(output.status.success(), "{}", stderr(&output));
        serde_json::from_str(&stdout(&output)).unwrap()
    };
    assert_eq!(
        value(&["--json", "remote"]),
        serde_json::json!({ "remote": null, "source": "default" })
    );
    fs::write(dir.join("a.txt"), "a").unwrap();
    assert!(
        gw(&dir, &["--server", &base, "import", "."])
            .status
            .success()
    );
    let copy = scratch("remote-copy").join("copy");
    assert!(
        gw(&dir, &["--server", &base, "clone", copy.to_str().unwrap()])
            .status
            .success()
    );
    assert_eq!(
        value(&["--json", "--server", &base, "remote"]),
        serde_json::json!({ "remote": base, "source": "flag" })
    );
    let in_copy = gw(&copy, &["--json", "remote"]);
    let shown: serde_json::Value = serde_json::from_str(&stdout(&in_copy)).unwrap();
    assert_eq!(
        shown,
        serde_json::json!({ "remote": base, "source": "working_copy" })
    );
    let set = value(&[
        "--json",
        "remote",
        "set",
        "--user",
        "https://graftwood.example",
    ]);
    assert_eq!(set["remote"], "https://graftwood.example");
    assert!(set["path"].as_str().unwrap().ends_with("graftwood/config"));
}

/// `gw` with extra environment variables, in `cwd`.
fn gw_env(cwd: &Path, env: &[(&str, &str)], args: &[&str]) -> Output {
    let mut command = Command::new(BINARY);
    command
        .current_dir(cwd)
        .env("XDG_CONFIG_HOME", cwd)
        .env_remove("GRAFTWOOD_SERVER")
        .arg("--no-daemon");
    for (name, value) in env {
        command.env(name, value);
    }
    command.args(args).output().unwrap()
}

#[test]
fn the_agent_variables_set_the_context_of_every_commit_and_a_flag_overrides_them() {
    let base = server();
    let dir = scratch("agent-env");
    fs::write(dir.join("a.txt"), "a").unwrap();
    assert!(
        gw(&dir, &["--server", &base, "import", "."])
            .status
            .success()
    );
    let env = [
        ("GRAFTWOOD_AGENT_NAME", "claude-code"),
        ("GRAFTWOOD_AGENT_MODEL", "from-env"),
        ("GRAFTWOOD_AGENT_SESSION", "s-1"),
        ("GRAFTWOOD_AGENT_TASK", ""),
    ];
    fs::write(dir.join("a.txt"), "b").unwrap();
    let committed = gw_env(
        &dir,
        &env,
        &["commit", "-m", "edit", "--meta", "agent.model=from-flag"],
    );
    assert!(committed.status.success(), "{}", stderr(&committed));
    let shown = gw(&dir, &["--json", "show", "main"]);
    let value: serde_json::Value = serde_json::from_str(&stdout(&shown)).unwrap();
    assert_eq!(
        value["metadata"],
        serde_json::json!({
            "agent.name": "claude-code",
            "agent.model": "from-flag",
            "agent.session": "s-1",
        }),
        "the empty task variable is not recorded, and the flag wins"
    );

    // A bad variable is refused before anything is committed.
    fs::write(dir.join("a.txt"), "c").unwrap();
    let long = "x".repeat(300);
    let refused = gw_env(
        &dir,
        &[("GRAFTWOOD_AGENT_TASK", &long)],
        &["--json", "commit", "-m", "no"],
    );
    assert_eq!(refused.status.code(), Some(1));
    let error: serde_json::Value = serde_json::from_str(&stderr(&refused)).unwrap();
    assert_eq!(error["error"]["code"], "BadMetadata");
    assert_eq!(
        stdout(&gw(&dir, &["status"])),
        "M a.txt\n",
        "nothing was committed"
    );
}
