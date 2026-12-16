//! The real `gw` binary against a real server.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use graftwood_client::{Client, Options};
use graftwood_core::{Change, ChangesetId, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::{MoveMode, NewChangeset};
use graftwood_server::InMemoryServer;
use graftwood_server::net::{AllowAll, Authenticator, Listener, NetConfig, StaticToken, serve};
use serde_json::Value;
use tokio::sync::oneshot;

const GW: &str = env!("CARGO_BIN_EXE_gw");

struct TestServer {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TestServer {
    fn start(auth: Arc<dyn Authenticator>) -> Self {
        let (tx, rx) = oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let tcp = Listener::tcp("127.0.0.1:0").await.unwrap();
                    ready.send(tcp.local_addr().unwrap()).unwrap();
                    serve(
                        vec![tcp],
                        Arc::new(InMemoryServer::in_memory()),
                        NetConfig::default(),
                        auth,
                        async {
                            let _ = rx.await;
                        },
                    )
                    .await;
                });
        });
        Self {
            addr: ready_rx.recv().unwrap(),
            stop: Some(tx),
            thread: Some(thread),
        }
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = self.stop.take().map(|s| s.send(()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

fn main_ref() -> RefName {
    RefName::new("main").unwrap()
}

/// Put files on the server as a new changeset and move main to it.
fn publish(
    client: &mut Client,
    parent: Option<ChangesetId>,
    files: &[(&str, &str)],
    deletes: &[&str],
) -> ChangesetId {
    let mut changes = Vec::new();
    for (path, content) in files {
        let blob = client.upload_blob(&repo(), content.as_bytes()).unwrap();
        changes.push(Change::Upsert {
            path: RepoPath::new(path).unwrap(),
            blob,
            mode: FileMode::Regular,
        });
    }
    changes.extend(deletes.iter().map(|p| Change::Delete {
        path: RepoPath::new(p).unwrap(),
    }));
    let id = client
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: parent.into_iter().collect(),
                changes,
                author: "seed".into(),
                message: "seed".into(),
                timestamp_secs: 1_700_000_000,
            },
        )
        .unwrap()
        .id;
    let current = client.get_ref(&repo(), &main_ref()).unwrap();
    client
        .move_ref(&repo(), &main_ref(), current, id, MoveMode::FastForwardOnly)
        .unwrap();
    id
}

struct Run {
    code: i32,
    out: String,
    err: String,
}

impl Run {
    fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.out))
    }
}

struct Env {
    server: TestServer,
    home: tempfile::TempDir,
    work: tempfile::TempDir,
}

impl Env {
    fn new() -> Self {
        Self::with(Arc::new(AllowAll))
    }

    fn with(auth: Arc<dyn Authenticator>) -> Self {
        Self {
            server: TestServer::start(auth),
            home: tempfile::tempdir().unwrap(),
            work: tempfile::tempdir().unwrap(),
        }
    }

    fn client(&self) -> Client {
        Client::connect_tcp(self.server.addr, &Options::default()).unwrap()
    }

    fn dir(&self, name: &str) -> PathBuf {
        self.work.path().join(name)
    }

    fn gw_in(&self, dir: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> Run {
        let mut cmd = Command::new(GW);
        cmd.env_clear()
            .env("HOME", self.home.path())
            .env("GW_SERVER", self.server.addr.to_string())
            .env("GW_REPO", "project")
            .env("GW_AUTHOR", "Ada <ada@example.com>")
            .envs(extra_env.iter().copied())
            .current_dir(dir)
            .args(args);
        let out = cmd.output().unwrap();
        Run {
            code: out.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&out.stdout).into_owned(),
            err: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn gw(&self, args: &[&str]) -> Run {
        self.gw_in(self.work.path(), args, &[])
    }
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

#[test]
fn the_everyday_loop_checkout_edit_diff_commit_land_log_blame() {
    let env = Env::new();
    let mut c = env.client();
    let v1 = publish(
        &mut c,
        None,
        &[
            ("README.md", "readme\n"),
            ("src/lib.rs", "one\ntwo\nthree\n"),
            ("src/old.rs", "old\n"),
        ],
        &[],
    );

    let out = env.gw(&["checkout", "main", "wc"]);
    assert_eq!(out.code, 0, "{}{}", out.out, out.err);
    assert!(out.out.contains("checked out 3 files"), "{}", out.out);
    let wc = env.dir("wc");
    assert_eq!(
        std::fs::read_to_string(wc.join("src/lib.rs")).unwrap(),
        "one\ntwo\nthree\n"
    );

    let status = env.gw_in(&wc, &["status"], &[]);
    assert_eq!(
        (status.code, status.out.contains("nothing changed")),
        (0, true),
        "{}",
        status.out
    );

    write(&wc.join("src/lib.rs"), "one\nTWO\nthree\nfour\n");
    write(&wc.join("NOTES.md"), "notes\n");
    std::fs::remove_file(wc.join("src/old.rs")).unwrap();
    let status = env.gw_in(&wc, &["status"], &[]);
    assert_eq!(
        status
            .out
            .lines()
            .filter(|l| l.len() > 2 && l.as_bytes()[1] == b' ')
            .map(|l| l[..1].to_owned())
            .collect::<Vec<_>>(),
        ["A", "M", "D"],
        "{}",
        status.out
    );

    let diff = env.gw_in(&wc, &["diff"], &[]);
    assert!(
        diff.out.contains("-two\n+TWO")
            && diff.out.contains("+four")
            && diff.out.contains("--- /dev/null"),
        "{}",
        diff.out
    );
    assert_eq!(
        env.gw_in(&wc, &["diff", "NOTES.md"], &[])
            .out
            .matches("@@ -")
            .count(),
        1,
        "a path limits the diff"
    );

    let commit = env.gw_in(&wc, &["commit", "-m", "Rework lib", "--land"], &[]);
    assert_eq!(commit.code, 0, "{}{}", commit.out, commit.err);
    assert!(commit.out.contains("landed on main"), "{}", commit.out);
    assert!(
        env.gw_in(&wc, &["status"], &[])
            .out
            .contains("nothing changed")
    );

    let mut c = env.client();
    let new_main = c.get_ref(&repo(), &main_ref()).unwrap().unwrap();
    assert_ne!(new_main, v1);

    let log = env.gw_in(&wc, &["log", "-n", "5"], &[]);
    assert!(
        log.out.lines().next().unwrap().contains("Rework lib")
            && log.out.contains("Ada <ada@example.com>"),
        "{}",
        log.out
    );
    assert_eq!(log.out.lines().count(), 2);
    let path_log = env.gw_in(&wc, &["log", "README.md"], &[]);
    assert_eq!(
        path_log.out.lines().count(),
        1,
        "README was only ever in the first changeset: {}",
        path_log.out
    );

    let blame = env.gw_in(&wc, &["blame", "src/lib.rs"], &[]);
    let rows: Vec<&str> = blame.out.lines().collect();
    assert_eq!(rows.len(), 4, "{}", blame.out);
    assert!(
        rows[0].contains("seed") && rows[0].ends_with("one"),
        "{}",
        rows[0]
    );
    assert!(
        rows[1].contains("Ada") && rows[1].ends_with("TWO"),
        "{}",
        rows[1]
    );

    let refs = env.gw_in(&wc, &["refs"], &[]);
    assert!(
        refs.out.contains(&new_main.to_hex()[..12]) && refs.out.contains("main"),
        "{}",
        refs.out
    );
}

#[test]
fn every_command_can_print_json_with_a_schema_and_its_name() {
    let env = Env::new();
    let mut c = env.client();
    publish(&mut c, None, &[("a.txt", "a\n"), ("d/b.txt", "b\n")], &[]);
    let wc = env.dir("wc");
    let checkout = env.gw(&["--json", "checkout", "main", "wc"]).json();
    assert_eq!(
        (checkout["schema"].as_u64(), checkout["command"].as_str()),
        (Some(1), Some("checkout"))
    );
    assert_eq!(checkout["files"], 2);

    write(&wc.join("a.txt"), "changed\n");
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["--json", "status"], "status"),
        (vec!["--json", "diff"], "diff"),
        (vec!["--json", "log"], "log"),
        (vec!["--json", "log", "a.txt"], "log"),
        (vec!["--json", "blame", "d/b.txt"], "blame"),
        (vec!["--json", "refs"], "refs"),
        (vec!["--json", "sparse", "list"], "sparse"),
        (vec!["--json", "update"], "update"),
        (vec!["--json", "commit", "-m", "m"], "commit"),
    ];
    for (args, name) in cases {
        let run = env.gw_in(&wc, &args, &[]);
        assert_eq!(run.code, 0, "{args:?}: {}{}", run.out, run.err);
        let v = run.json();
        assert_eq!(
            (v["schema"].as_u64(), v["command"].as_str()),
            (Some(1), Some(name)),
            "{args:?}"
        );
    }
    let status = env.gw_in(&wc, &["--json", "status"], &[]).json();
    assert_eq!(status["clean"], true);
    let log = env.gw_in(&wc, &["--json", "log"], &[]).json();
    assert_eq!(log["entries"][0]["message"], "m");
    assert_eq!(log["entries"][0]["author"], "Ada <ada@example.com>");
}

#[test]
fn updating_with_overlapping_edits_exits_3_and_blocks_commits_until_resolved() {
    let env = Env::new();
    let mut c = env.client();
    let text = "1\n2\n3\n4\n5\n6\n7\n8\n";
    let v1 = publish(&mut c, None, &[("f.txt", text)], &[]);
    env.gw(&["checkout", "main", "a"]);
    let a = env.dir("a");
    write(&a.join("f.txt"), "1\n2\n3\nmine\n5\n6\n7\n8\n");
    // Someone else lands a different change to the same line.
    publish(
        &mut c,
        Some(v1),
        &[("f.txt", "1\n2\n3\ntheirs\n5\n6\n7\n8\n")],
        &[],
    );

    let update = env.gw_in(&a, &["update"], &[]);
    assert_eq!(update.code, 3, "{}{}", update.out, update.err);
    assert!(update.out.contains("conflict: f.txt"), "{}", update.out);
    assert!(
        std::fs::read_to_string(a.join("f.txt"))
            .unwrap()
            .contains("<<<<<<< ours")
    );
    let status = env.gw_in(&a, &["--json", "status"], &[]).json();
    assert_eq!(status["conflicts"][0]["path"], "f.txt");

    let blocked = env.gw_in(&a, &["--json", "commit", "-m", "x"], &[]);
    assert_eq!(blocked.code, 7);
    let err = blocked.json();
    assert_eq!(err["error"]["kind"], "working_copy");
    assert!(
        err["error"]["next"]
            .as_str()
            .unwrap()
            .contains("gw resolve"),
        "{err}"
    );

    let unfinished = env.gw_in(&a, &["resolve", "f.txt"], &[]);
    assert_eq!(unfinished.code, 7, "markers are still in the file");
    let ok = env.gw_in(&a, &["resolve", "f.txt", "--theirs"], &[]);
    assert_eq!(ok.code, 0, "{}{}", ok.out, ok.err);
    assert!(
        env.gw_in(&a, &["status"], &[])
            .out
            .contains("nothing changed")
    );
}

#[test]
fn a_commit_that_cannot_land_cleanly_is_reported_as_conflicts() {
    let env = Env::new();
    let mut c = env.client();
    let v1 = publish(&mut c, None, &[("f.txt", "1\n2\n3\n")], &[]);
    env.gw(&["checkout", "main", "a"]);
    let a = env.dir("a");
    write(&a.join("f.txt"), "1\nmine\n3\n");
    publish(&mut c, Some(v1), &[("f.txt", "1\ntheirs\n3\n")], &[]);
    let run = env.gw_in(&a, &["commit", "-m", "mine", "--land"], &[]);
    assert_eq!(run.code, 3, "{}{}", run.out, run.err);
    assert!(
        run.out.contains("not landed") && run.out.contains("f.txt"),
        "{}",
        run.out
    );
}

#[test]
fn revert_and_rebase_work_through_the_server() {
    let env = Env::new();
    let mut c = env.client();
    let v1 = publish(&mut c, None, &[("a.txt", "a\n"), ("b.txt", "b\n")], &[]);
    let v2 = publish(&mut c, Some(v1), &[("a.txt", "a changed\n")], &[]);

    env.gw(&["checkout", &v1.to_hex(), "wc"]);
    let wc = env.dir("wc");
    let rebase = env.gw_in(&wc, &["--json", "rebase"], &[]);
    assert_eq!(rebase.code, 0, "{}{}", rebase.out, rebase.err);
    // v1 is an ancestor of main, so there is nothing to rebase.
    assert_eq!(rebase.json()["result"], "nothing_to_do");
    assert_eq!(env.gw_in(&wc, &["update"], &[]).code, 0);
    assert_eq!(
        std::fs::read_to_string(wc.join("a.txt")).unwrap(),
        "a changed\n"
    );

    let revert = env.gw_in(&wc, &["--json", "revert", &v2.to_hex()], &[]);
    assert_eq!(revert.code, 0, "{}{}", revert.out, revert.err);
    let reverted = revert.json()["changeset"].as_str().unwrap().to_owned();
    let land = env.gw_in(&wc, &["land", &reverted], &[]);
    assert_eq!(land.code, 0, "{}{}", land.out, land.err);
    assert_eq!(env.gw_in(&wc, &["update"], &[]).code, 0);
    assert_eq!(
        std::fs::read_to_string(wc.join("a.txt")).unwrap(),
        "a\n",
        "the revert undid the change"
    );
}

#[test]
fn a_sparse_checkout_and_changing_the_sparse_set() {
    let env = Env::new();
    let mut c = env.client();
    publish(
        &mut c,
        None,
        &[
            ("README.md", "r\n"),
            ("src/a.rs", "a\n"),
            ("docs/d.md", "d\n"),
        ],
        &[],
    );
    let out = env.gw(&["checkout", "main", "wc", "--sparse", "src"]);
    assert_eq!(out.code, 0, "{}{}", out.out, out.err);
    let wc = env.dir("wc");
    assert!(
        wc.join("src/a.rs").exists() && wc.join("README.md").exists() && !wc.join("docs").exists()
    );
    assert_eq!(env.gw_in(&wc, &["sparse", "list"], &[]).out.trim(), "src");
    assert_eq!(env.gw_in(&wc, &["sparse", "add", "docs"], &[]).code, 0);
    assert!(wc.join("docs/d.md").exists());
    assert_eq!(env.gw_in(&wc, &["sparse", "set"], &[]).code, 0);
    assert!(
        wc.join("src/a.rs").exists(),
        "an empty set means everything"
    );
}

#[test]
fn failures_have_stable_exit_codes_and_say_what_to_do() {
    let env = Env::new();
    let mut c = env.client();
    publish(&mut c, None, &[("a.txt", "a\n")], &[]);
    env.gw(&["checkout", "main", "wc"]);
    let wc = env.dir("wc");

    // Not a working copy.
    let out = env.gw(&["status"]);
    assert_eq!(out.code, 7);
    assert!(
        out.err.contains("not inside a working copy") && out.err.contains("next:"),
        "{}",
        out.err
    );

    // Nothing to commit.
    let nothing = env.gw_in(&wc, &["commit", "-m", "x"], &[]);
    assert_eq!(nothing.code, 7);
    assert!(nothing.err.contains("nothing to commit"), "{}", nothing.err);

    // Unknown ref and unknown changeset.
    assert_eq!(
        env.gw_in(&wc, &["log", "--rev", "no-such-ref"], &[]).code,
        6
    );
    assert_eq!(
        env.gw_in(&wc, &["log", "--rev", &"ab".repeat(32)], &[])
            .code,
        6
    );
    assert_eq!(env.gw_in(&wc, &["blame", "missing.txt"], &[]).code, 6);

    // Usage errors.
    assert_eq!(env.gw_in(&wc, &["log", "--rev", "a//b"], &[]).code, 2);
    assert_eq!(env.gw_in(&wc, &["frobnicate"], &[]).code, 2);
    let no_server = env.gw_in(env.work.path(), &["checkout", "main"], &[("GW_SERVER", "")]);
    assert_eq!(no_server.code, 2);
    assert!(
        no_server.err.contains("no server is configured") && no_server.err.contains("--server"),
        "{}",
        no_server.err
    );

    // Unreachable server.
    let down = env.gw_in(&wc, &["log"], &[("GW_SERVER", "127.0.0.1:1")]);
    assert_eq!(down.code, 4, "{}", down.err);
    let json = env
        .gw_in(&wc, &["--json", "log"], &[("GW_SERVER", "127.0.0.1:1")])
        .json();
    assert_eq!(
        (
            json["error"]["kind"].as_str(),
            json["error"]["exit_code"].as_u64()
        ),
        (Some("unavailable"), Some(4))
    );
}

#[test]
fn credentials_are_required_when_the_server_wants_them() {
    let env = Env::with(Arc::new(StaticToken::new("sesame")));
    let denied = env.gw(&["refs"]);
    assert_eq!(denied.code, 5, "{}", denied.err);
    assert!(denied.err.contains("GW_TOKEN"), "{}", denied.err);
    let ok = env.gw_in(env.work.path(), &["refs"], &[("GW_TOKEN", "sesame")]);
    assert_eq!(ok.code, 0, "{}{}", ok.out, ok.err);
    assert!(!ok.out.contains("sesame") && !ok.err.contains("sesame"));
}

// ---- the machine-readable contract (task 5.13) ----

fn types_match(spec: &str, value: &Value) -> bool {
    spec.split('|').any(|t| match t {
        "string" => value.is_string(),
        "int" => value.is_u64() || value.is_i64(),
        "bool" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        other => panic!("unknown type {other:?} in the schema"),
    })
}

/// Check a document against a shape from `gw schema`: every required field is
/// there with an allowed type. Extra fields are allowed, as they may be added.
fn conforms(value: &Value, shape: &Value, what: &str) {
    for (field, spec) in shape.as_object().expect("a shape is an object") {
        let spec = spec.as_str().expect("a type is a string");
        let (spec, optional) = spec.strip_suffix('?').map_or((spec, false), |s| (s, true));
        match value.get(field) {
            None => assert!(
                optional,
                "{what}: the field {field:?} is missing in {value}"
            ),
            Some(v) => assert!(
                types_match(spec, v),
                "{what}: {field:?} should be {spec} but is {v}"
            ),
        }
    }
}

#[test]
fn the_json_of_every_command_follows_the_published_schema_and_exit_codes_are_documented() {
    let env = Env::new();
    let schema = env.gw(&["schema"]).json();
    assert_eq!(schema["schema_version"], 1);
    let commands = schema["commands"].as_object().unwrap().clone();

    let mut c = env.client();
    let text = "1\n2\n3\n4\n5\n6\n";
    let v1 = publish(&mut c, None, &[("f.txt", text), ("d/g.txt", "g\n")], &[]);
    let mut seen: std::collections::BTreeSet<String> = ["schema".to_owned()].into();
    let mut check = |run: &Run, what: &str| {
        let v = run.json();
        assert_eq!(v["schema"], 1, "{what}");
        let command = v["command"]
            .as_str()
            .unwrap_or_else(|| panic!("{what}: no command in {v}"))
            .to_owned();
        conforms(&v, &commands[&command], &command);
        seen.insert(command);
    };

    check(&env.gw(&["--json", "checkout", "main", "a"]), "checkout");
    let a = env.dir("a");
    write(&a.join("f.txt"), "1\n2\n3\nmine\n5\n6\n");
    write(&a.join("new.txt"), "n\n");
    check(&env.gw_in(&a, &["--json", "status"], &[]), "status");
    check(&env.gw_in(&a, &["--json", "diff"], &[]), "diff");
    check(&env.gw_in(&a, &["--json", "restore", "d"], &[]), "restore");
    check(&env.gw_in(&a, &["--json", "log"], &[]), "log");
    check(&env.gw_in(&a, &["--json", "log", "f.txt"], &[]), "log path");
    check(
        &env.gw_in(&a, &["--json", "blame", "d/g.txt"], &[]),
        "blame",
    );
    check(&env.gw_in(&a, &["--json", "refs"], &[]), "refs");
    check(
        &env.gw_in(&a, &["--json", "sparse", "list"], &[]),
        "sparse list",
    );
    check(
        &env.gw_in(&a, &["--json", "sparse", "set", "d"], &[]),
        "sparse set",
    );
    check(
        &env.gw_in(&a, &["--json", "sparse", "set"], &[]),
        "sparse unset",
    );
    // A conflict, then everything that follows from one.
    publish(
        &mut c,
        Some(v1),
        &[("f.txt", "1\n2\n3\ntheirs\n5\n6\n")],
        &[],
    );
    let update = env.gw_in(&a, &["--json", "update"], &[]);
    assert_eq!(update.code, 3);
    check(&update, "update with a conflict");
    check(
        &env.gw_in(&a, &["--json", "resolve", "f.txt", "--theirs"], &[]),
        "resolve",
    );
    check(
        &env.gw_in(&a, &["--json", "commit", "-m", "work", "--land"], &[]),
        "commit",
    );
    let main = c.get_ref(&repo(), &main_ref()).unwrap().unwrap().to_hex();
    check(&env.gw_in(&a, &["--json", "land", &main], &[]), "land");
    check(&env.gw_in(&a, &["--json", "rebase"], &[]), "rebase");
    check(&env.gw_in(&a, &["--json", "revert", &main], &[]), "revert");

    // Every command in the schema was seen producing conforming output.
    for name in commands.keys() {
        assert!(seen.contains(name), "no test produced output for {name}");
    }

    // Errors have one shape whatever went wrong.
    let error = env
        .gw_in(&a, &["--json", "log", "--rev", "nope"], &[])
        .json();
    assert_eq!(error["schema"], 1);
    conforms(&error["error"], &schema["error"]["error_fields"], "error");

    // The documented exit codes are the ones used.
    let codes = schema["exit_codes"].as_object().unwrap();
    assert_eq!(codes.len(), 9);
    for code in 0..=8 {
        assert!(
            codes.contains_key(&code.to_string()),
            "exit code {code} is not documented"
        );
    }
}

#[test]
fn gw_never_waits_for_input() {
    // With no terminal and nothing on stdin, every command finishes.
    let env = Env::new();
    let mut c = env.client();
    publish(&mut c, None, &[("a.txt", "a\n")], &[]);
    env.gw(&["checkout", "main", "a"]);
    let a = env.dir("a");
    write(&a.join("a.txt"), "changed\n");
    for args in [
        vec!["status"],
        vec!["diff"],
        vec!["commit", "-m", "m"],
        vec!["update"],
        vec!["refs"],
    ] {
        let mut cmd = Command::new(GW);
        cmd.env_clear()
            .env("HOME", env.home.path())
            .env("GW_SERVER", env.server.addr.to_string())
            .env("GW_REPO", "project")
            .current_dir(&a)
            .stdin(std::process::Stdio::null())
            .args(&args);
        let started = std::time::Instant::now();
        let out = cmd.output().unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "{args:?} took too long"
        );
        assert!(out.status.code().is_some(), "{args:?}");
    }
}

#[test]
fn restore_discards_edits_and_brings_back_deleted_files() {
    let env = Env::new();
    let mut c = env.client();
    publish(
        &mut c,
        None,
        &[("a.txt", "a\n"), ("d/b.txt", "b\n"), ("d/c.txt", "c\n")],
        &[],
    );
    env.gw(&["checkout", "main", "wc"]);
    let wc = env.dir("wc");
    write(&wc.join("a.txt"), "edited\n");
    std::fs::remove_file(wc.join("d/b.txt")).unwrap();
    write(&wc.join("d/c.txt"), "also edited\n");
    write(&wc.join("new.txt"), "keep me\n");

    let one = env.gw_in(&wc, &["restore", "a.txt"], &[]);
    assert_eq!(one.code, 0, "{}{}", one.out, one.err);
    assert_eq!(std::fs::read_to_string(wc.join("a.txt")).unwrap(), "a\n");
    let dir = env.gw_in(&wc, &["--json", "restore", "d"], &[]);
    assert_eq!(
        dir.json()["restored"],
        serde_json::json!(["d/b.txt", "d/c.txt"])
    );
    assert_eq!(std::fs::read_to_string(wc.join("d/b.txt")).unwrap(), "b\n");
    let status = env.gw_in(&wc, &["status"], &[]);
    assert!(
        status.out.contains("A new.txt") && !status.out.contains(" a.txt"),
        "{}",
        status.out
    );

    // An unchanged file restores to nothing, and a new file is not a thing to restore.
    assert!(
        env.gw_in(&wc, &["restore", "a.txt"], &[])
            .out
            .contains("nothing to restore")
    );
    let bad = env.gw_in(&wc, &["restore", "new.txt"], &[]);
    assert_eq!(bad.code, 7, "{}", bad.err);
    assert_eq!(
        std::fs::read_to_string(wc.join("new.txt")).unwrap(),
        "keep me\n",
        "never touched"
    );
    assert_eq!(
        env.gw_in(&wc, &["restore"], &[]).code,
        2,
        "naming nothing is a usage error"
    );
}
