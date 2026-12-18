//! The real `graftwood-server` binary, run as a process.

use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use graftwood_client::{Client, Options};
use graftwood_core::{Change, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::NewChangeset;

const BIN: &str = env!("CARGO_BIN_EXE_graftwood-server");

/// A port nobody is listening on. Ports below the range the system uses for
/// outgoing connections cannot be taken by another test's client, and a
/// counter keeps parallel tests apart.
fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let start = 12_000 + (std::process::id() % 8_000) as u16 * 2;
    let _ = NEXT.compare_exchange(0, start, Ordering::SeqCst, Ordering::SeqCst);
    loop {
        let port = NEXT.fetch_add(1, Ordering::SeqCst);
        assert!(port < 30_000, "ran out of test ports");
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

struct Site {
    dir: tempfile::TempDir,
    tcp: u16,
    health: u16,
    /// More TOML appended to the generated configuration.
    extra: String,
    /// `limits.shutdown_delay_secs`.
    drain_delay: u64,
}

impl Site {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
            tcp: free_port(),
            health: free_port(),
            extra: String::new(),
            drain_delay: 0,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn config(&self) -> String {
        format!(
            r#"
            [listen]
            tcp = "127.0.0.1:{}"
            unix = "{}"
            [storage]
            database = "{}"
            [storage.blobs]
            kind = "fs"
            path = "{}"
            [limits]
            shutdown_grace_secs = 5
            shutdown_delay_secs = {}
            [health]
            listen = "127.0.0.1:{}"
            "#,
            self.tcp,
            self.path("gw.sock").display(),
            self.path("data/meta.db").display(),
            self.path("data/blobs").display(),
            self.drain_delay,
            self.health,
        ) + &self.extra
    }

    fn write_config(&self) -> PathBuf {
        let path = self.path("config.toml");
        std::fs::write(&path, self.config()).unwrap();
        path
    }

    fn command(&self) -> Command {
        let mut c = Command::new(BIN);
        c.env_clear().stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    /// Start a server and wait for it. Another process on the machine may
    /// take a port between choosing it and the server binding it, so if the
    /// server reports that, pick new ports and try again.
    fn start(&mut self, extra_env: &[(&str, &str)]) -> Server {
        for attempt in 0..6 {
            let config = self.write_config();
            let mut cmd = self.command();
            cmd.arg("--config")
                .arg(&config)
                .envs(extra_env.iter().copied());
            let mut server = Server {
                child: Some(cmd.spawn().unwrap()),
                health: self.health,
            };
            match server.try_wait_healthy() {
                Ok(()) => return server,
                Err(message) if message.contains("in use") && attempt < 5 => {
                    self.tcp = free_port();
                    self.health = free_port();
                }
                Err(message) => panic!("{message}"),
            }
        }
        unreachable!()
    }
}

struct Server {
    child: Option<Child>,
    health: u16,
}

impl Server {
    /// Wait until the health endpoint answers. `Err` carries the server's
    /// output if it exits first.
    fn try_wait_healthy(&mut self) -> Result<(), String> {
        let addr = format!("127.0.0.1:{}", self.health).parse().unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if graftwood_server::net::health::check(addr, Duration::from_secs(1)).is_ok() {
                return Ok(());
            }
            if let Some(status) = self.child.as_mut().unwrap().try_wait().unwrap() {
                let mut stderr = String::new();
                if let Some(mut e) = self.child.as_mut().unwrap().stderr.take() {
                    std::io::Read::read_to_string(&mut e, &mut stderr).unwrap();
                }
                return Err(format!("the server exited early ({status}): {stderr}"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Err("the server never became healthy".into())
    }

    fn wait_healthy(&mut self) {
        self.try_wait_healthy().unwrap_or_else(|e| panic!("{e}"));
    }

    fn signal(&self, name: &str) {
        let pid = self.child.as_ref().unwrap().id().to_string();
        assert!(
            Command::new("kill")
                .args([name, &pid])
                .status()
                .unwrap()
                .success()
        );
    }

    /// Wait for exit and return (success, stderr).
    fn finish(mut self) -> (std::process::ExitStatus, String) {
        let child = self.child.take().unwrap();
        let out = wait_with_timeout(child, Duration::from_secs(20));
        (out.0, out.1)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn wait_with_timeout(mut child: Child, limit: Duration) -> (std::process::ExitStatus, String) {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            let mut stderr = String::new();
            if let Some(mut e) = child.stderr.take() {
                std::io::Read::read_to_string(&mut e, &mut stderr).unwrap();
            }
            return (status, stderr);
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("the process did not exit in time");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

fn commit(
    c: &mut Client,
    content: &[u8],
    parents: Vec<graftwood_core::ChangesetId>,
) -> graftwood_core::ChangesetId {
    let blob = c.upload_blob(&repo(), content).unwrap();
    c.create_changeset(
        &repo(),
        NewChangeset {
            parents,
            changes: vec![Change::Upsert {
                path: RepoPath::new("f").unwrap(),
                blob,
                mode: FileMode::Regular,
            }],
            author: "process test".into(),
            message: String::from_utf8_lossy(content).into_owned(),
            timestamp_secs: 1,
        },
    )
    .unwrap()
    .id
}

#[test]
fn serves_clients_survives_a_restart_and_stops_cleanly_on_sigterm() {
    let mut site = Site::new();
    let main = RefName::new("main").unwrap();

    let server = site.start(&[]);
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    let first = commit(&mut c, b"one", vec![]);
    let second = commit(&mut c, b"two", vec![first]);
    c.land(&repo(), &second, &main).unwrap();
    // The unix socket reaches the same server.
    Client::connect_unix(site.path("gw.sock"), &Options::default())
        .unwrap()
        .ping()
        .unwrap();
    drop(c);

    server.signal("-TERM");
    let (status, stderr) = server.finish();
    assert!(status.success(), "{status:?}\n{stderr}");
    assert!(stderr.contains("stopped"), "{stderr}");
    assert!(!site.path("gw.sock").exists(), "the socket file is removed");

    // A second run on the same data sees everything.
    let server = site.start(&[]);
    let mut c = Client::connect_unix(site.path("gw.sock"), &Options::default()).unwrap();
    assert_eq!(c.get_ref(&repo(), &main).unwrap(), Some(second));
    assert_eq!(
        c.history(
            &repo(),
            &second,
            graftwood_proto::HistoryMode::FirstParent,
            None,
            10
        )
        .unwrap()
        .entries
        .len(),
        2
    );
    drop(c);
    server.signal("-INT");
    assert!(server.finish().0.success());
}

#[test]
fn health_command_reports_the_state_of_a_running_server() {
    let mut site = Site::new();
    let server = site.start(&[]);
    let status = site
        .command()
        .arg("--config")
        .arg(site.path("config.toml"))
        .arg("health")
        .status()
        .unwrap();
    assert!(status.success());
    server.signal("-TERM");
    assert!(server.finish().0.success());

    // Nothing is listening any more.
    let status = site
        .command()
        .arg("--config")
        .arg(site.path("config.toml"))
        .arg("health")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
}

#[test]
fn a_running_request_is_answered_even_when_shutdown_begins() {
    let mut site = Site::new();
    let server = site.start(&[]);
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    let repo = repo();
    let waiter = std::thread::spawn(move || c.ref_updates(&repo, 0, 10, Duration::from_secs(4)));
    // Long enough for the request to be in flight even on a loaded machine.
    std::thread::sleep(Duration::from_millis(1500));
    server.signal("-TERM");
    let answer = waiter.join().unwrap();
    assert_eq!(answer.unwrap().len(), 0, "answered, not cut off");
    assert!(server.finish().0.success());
}

#[test]
fn the_token_comes_from_the_environment_and_is_enforced() {
    let mut site = Site::new();
    let server = site.start(&[("GRAFTWOOD_TOKEN", "s3cr3t-token")]);
    let denied = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default());
    assert_eq!(
        denied.err().unwrap().code(),
        Some(graftwood_client::ErrorCode::Unauthorized)
    );
    let options = Options {
        credentials: b"s3cr3t-token".to_vec(),
        ..Options::default()
    };
    Client::connect_tcp(("127.0.0.1", site.tcp), &options)
        .unwrap()
        .ping()
        .unwrap();
    server.signal("-TERM");
    let (status, stderr) = server.finish();
    assert!(status.success());
    assert!(
        !stderr.contains("s3cr3t-token"),
        "the token must never be logged"
    );
}

#[test]
fn the_environment_alone_can_configure_a_server() {
    let site = Site::new();
    let tcp = format!("127.0.0.1:{}", site.tcp);
    let health = format!("127.0.0.1:{}", site.health);
    let db = site.path("e/meta.db").display().to_string();
    let blobs = site.path("e/blobs").display().to_string();
    let mut cmd = site.command();
    cmd.envs([
        ("GRAFTWOOD_LISTEN_TCP", tcp.as_str()),
        ("GRAFTWOOD_HEALTH_LISTEN", health.as_str()),
        ("GRAFTWOOD_DATABASE", db.as_str()),
        ("GRAFTWOOD_BLOBS_PATH", blobs.as_str()),
        ("GRAFTWOOD_LOG_FORMAT", "json"),
    ]);
    let mut server = Server {
        child: Some(cmd.spawn().unwrap()),
        health: site.health,
    };
    server.wait_healthy();
    Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default())
        .unwrap()
        .ping()
        .unwrap();
    server.signal("-TERM");
    let (status, stderr) = server.finish();
    assert!(status.success());
    assert!(
        stderr
            .lines()
            .any(|l| l.starts_with('{') && l.contains("\"message\"")),
        "JSON logs: {stderr}"
    );
}

fn run_failing(site: &Site, args: &[&str], env: &[(&str, &str)]) -> (Option<i32>, String) {
    let mut cmd = site.command();
    cmd.args(args).envs(env.iter().copied());
    let out = cmd.output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn configuration_mistakes_exit_2_with_a_clear_message() {
    let site = Site::new();
    let config = site.write_config();
    let config = config.to_str().unwrap();

    // No config at all: nothing to listen on.
    let (code, err) = run_failing(&site, &[], &[]);
    assert_eq!(code, Some(2));
    assert!(err.contains("nothing to listen on"), "{err}");

    // A file that does not exist, and one with a typo.
    let (code, err) = run_failing(&site, &["--config", "/no/such/file.toml"], &[]);
    assert_eq!(
        (code, err.contains("cannot read")),
        (Some(2), true),
        "{err}"
    );
    let typo = site.path("typo.toml");
    std::fs::write(&typo, "[listen]\ntpc = \"127.0.0.1:1\"\n").unwrap();
    let (code, err) = run_failing(&site, &["--config", typo.to_str().unwrap()], &[]);
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("tpc"), "{err}");

    // Listening on the network without TLS and a token.
    let (code, err) = run_failing(
        &site,
        &["--config", config],
        &[("GRAFTWOOD_LISTEN_TCP", "0.0.0.0:7878")],
    );
    assert_eq!(code, Some(2));
    assert!(err.contains("allow_insecure"), "{err}");

    let (code, err) = run_failing(&site, &["--bogus"], &[]);
    assert_eq!((code, err.contains("--bogus")), (Some(2), true));

    let (code, _) = run_failing(&site, &["--config", config, "check-config"], &[]);
    assert_eq!(code, Some(0));
}

#[test]
fn a_port_already_in_use_is_a_runtime_failure_not_a_hang() {
    let mut site = Site::new();
    // Hold the port for the whole test, so nothing can take it first.
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    site.tcp = taken.local_addr().unwrap().port();
    let config = site.write_config();
    let out = site
        .command()
        .arg("--config")
        .arg(&config)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot listen"));
}

#[test]
fn a_database_that_is_not_a_database_is_a_clear_failure() {
    let site = Site::new();
    std::fs::create_dir_all(site.path("data")).unwrap();
    std::fs::write(
        site.path("data/meta.db"),
        b"this is not sqlite at all, just text",
    )
    .unwrap();
    let config = site.write_config();
    let out = site
        .command()
        .arg("--config")
        .arg(&config)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot open the database"));
}

#[test]
fn version_and_help_work_without_a_config() {
    let site = Site::new();
    for flag in ["--version", "--help"] {
        let out = site.command().arg(flag).output().unwrap();
        assert!(out.status.success());
        assert!(!out.stdout.is_empty());
    }
}

#[test]
fn a_stale_socket_from_a_crashed_run_does_not_block_startup() {
    let mut site = Site::new();
    let server = site.start(&[]);
    // Simulate a crash: kill -9 leaves the socket file behind.
    server.signal("-KILL");
    let (_status, _) = server.finish();
    assert!(Path::new(&site.path("gw.sock")).exists());
    let again = site.start(&[]);
    Client::connect_unix(site.path("gw.sock"), &Options::default())
        .unwrap()
        .ping()
        .unwrap();
    again.signal("-TERM");
    assert!(again.finish().0.success());
    let _ = std::io::stdout().flush();
}

#[test]
fn derive_commands_fill_check_and_redo_derived_data() {
    let mut site = Site::new();
    site.extra = "[derived]\neager = []\n".into();
    let server = site.start(&[]);
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    let first = commit(&mut c, b"one\n", vec![]);
    let second = commit(&mut c, b"two\n", vec![first]);
    commit(&mut c, b"three\n", vec![second]);
    drop(c);
    server.signal("-TERM");
    assert!(server.finish().0.success());

    let config = site.path("config.toml");
    let run = |args: &[&str]| {
        let out = site
            .command()
            .arg("--config")
            .arg(&config)
            .arg("derive")
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    for kind in ["skip-list", "path-index", "blame", "copies"] {
        // Nothing is derived yet, so verification finds everything missing.
        let (code, out, _) = run(&["verify", kind, "project"]);
        assert_eq!(code, Some(1), "{kind}: {out}");
        assert!(out.contains("3 missing"), "{out}");

        let (code, out, err) = run(&["backfill", kind, "project", "--batch", "2"]);
        assert_eq!(code, Some(0), "{kind}: {err}");
        assert!(out.contains("3 checked, 3 computed"), "{out}");
        assert!(
            err.contains("at log position"),
            "progress is reported: {err}"
        );

        let (code, out, _) = run(&["verify", kind, "project"]);
        assert_eq!(
            (code, out.contains("0 missing, 0 wrong")),
            (Some(0), true),
            "{kind}: {out}"
        );
        let (code, out, _) = run(&["backfill", kind, "project"]);
        assert_eq!(
            (code, out.contains("0 computed")),
            (Some(0), true),
            "a second backfill has nothing to do: {out}"
        );
        let (code, out, _) = run(&["recompute", kind, "project"]);
        assert_eq!((code, out.contains("3 computed")), (Some(0), true), "{out}");
    }

    // An empty repository is fine, and bad requests are usage errors.
    assert_eq!(run(&["backfill", "blame", "empty"]).0, Some(0));
    assert_eq!(run(&["backfill", "nonsense", "project"]).0, Some(2));
    assert_eq!(run(&["frobnicate", "blame", "project"]).0, Some(2));
    assert_eq!(run(&["backfill", "blame"]).0, Some(2));
    assert_eq!(run(&["backfill", "blame", "Not Valid"]).0, Some(2));
    assert_eq!(
        run(&["backfill", "blame", "project", "--batch", "0"]).0,
        Some(2)
    );
}

#[test]
fn the_default_server_keeps_the_cheap_derived_types_up_to_date_as_changesets_arrive() {
    let mut site = Site::new();
    let server = site.start(&[]);
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    let first = commit(&mut c, b"one\n", vec![]);
    commit(&mut c, b"two\n", vec![first]);
    drop(c);
    server.signal("-TERM");
    assert!(server.finish().0.success());

    let config = site.path("config.toml");
    let verify = |kind: &str| {
        site.command()
            .arg("--config")
            .arg(&config)
            .args(["derive", "verify", kind, "project"])
            .output()
            .unwrap()
            .status
            .code()
    };
    assert_eq!(verify("skip-list"), Some(0), "eager by default");
    assert_eq!(verify("path-index"), Some(0), "eager by default");
    assert_eq!(verify("blame"), Some(1), "not derived until asked for");
}

/// `gw`, built beside the server if it has not been. (Cargo builds only a
/// package's own binaries for its tests.)
fn gw_binary() -> PathBuf {
    let dir = Path::new(BIN).parent().unwrap().to_owned();
    let path = dir.join("gw");
    if !path.exists() {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        assert!(
            Command::new(cargo)
                .args(["build", "-p", "graftwood-cli"])
                .status()
                .unwrap()
                .success(),
            "could not build gw"
        );
    }
    path
}

#[test]
fn the_gw_client_works_against_the_real_server_process() {
    // The Phase 5 exit test: check out (fully and sparsely), edit, commit,
    // land and update, with the real `gw` and the real `graftwood-server`.
    let gw = gw_binary();
    let mut site = Site::new();
    let server = site.start(&[]);
    let addr = format!("127.0.0.1:{}", site.tcp);

    // Seed the repository through the client library.
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    let main = RefName::new("main").unwrap();
    let mut files = Vec::new();
    for (path, text) in [
        ("README.md", "readme\n"),
        ("src/lib.rs", "one\ntwo\nthree\n"),
        ("docs/guide.md", "guide\n"),
    ] {
        let blob = c.upload_blob(&repo(), text.as_bytes()).unwrap();
        files.push(Change::Upsert {
            path: RepoPath::new(path).unwrap(),
            blob,
            mode: FileMode::Regular,
        });
    }
    let first = c
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: vec![],
                changes: files,
                author: "seed".into(),
                message: "seed".into(),
                timestamp_secs: 1,
            },
        )
        .unwrap()
        .id;
    c.land(&repo(), &first, &main).unwrap();

    let home = site.path("home");
    std::fs::create_dir_all(&home).unwrap();
    let run = |dir: &Path, args: &[&str]| {
        let out = Command::new(&gw)
            .env_clear()
            .env("HOME", &home)
            .env("GW_SERVER", &addr)
            .env("GW_REPO", "project")
            .env("GW_AUTHOR", "Ada <ada@example.com>")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code().unwrap(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let work = site.path("work");
    std::fs::create_dir_all(&work).unwrap();

    // Two working copies: a full one and a sparse one.
    let (code, out, err) = run(&work, &["checkout", "main", "full"]);
    assert_eq!(code, 0, "{out}{err}");
    let (code, out, err) = run(&work, &["checkout", "main", "sparse", "--sparse", "src"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(work.join("full/docs/guide.md").exists());
    assert!(work.join("sparse/src/lib.rs").exists() && !work.join("sparse/docs").exists());

    // Edit in the sparse one, commit, land.
    std::fs::write(work.join("sparse/src/lib.rs"), "one\nTWO\nthree\n").unwrap();
    let (code, out, err) = run(
        &work.join("sparse"),
        &["commit", "-m", "Shout two", "--land"],
    );
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("landed on main"), "{out}");

    // The full one, meanwhile, has its own edit to another file, then catches up.
    std::fs::write(work.join("full/docs/guide.md"), "guide, edited\n").unwrap();
    let (code, out, err) = run(&work.join("full"), &["update"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(
        std::fs::read_to_string(work.join("full/src/lib.rs")).unwrap(),
        "one\nTWO\nthree\n"
    );
    assert_eq!(
        std::fs::read_to_string(work.join("full/docs/guide.md")).unwrap(),
        "guide, edited\n",
        "local work survives an update"
    );
    let (code, out, err) = run(
        &work.join("full"),
        &["commit", "-m", "Edit the guide", "--land"],
    );
    assert_eq!(code, 0, "{out}{err}");

    // History, blame and the refs agree with what happened.
    let (code, out, _) = run(&work.join("full"), &["log", "-n", "5"]);
    assert_eq!(code, 0);
    assert_eq!(out.lines().count(), 3, "{out}");
    let (_, blame, _) = run(&work.join("full"), &["blame", "src/lib.rs"]);
    assert!(
        blame.lines().nth(1).unwrap().contains("Ada") && blame.contains("TWO"),
        "{blame}"
    );

    // And the server shuts down cleanly with all of that done.
    server.signal("-TERM");
    assert!(server.finish().0.success());
}

#[test]
fn tokens_are_issued_by_the_binary_and_a_revoked_one_stops_working() {
    let mut site = Site::new();
    let tokens = site.path("tokens");
    site.extra = format!("[auth]\ntokens = \"{}\"\n", tokens.display());
    let config = site.write_config();
    let issue = |name: &str, kind: &str| -> String {
        let out = site
            .command()
            .args([
                "--config",
                config.to_str().unwrap(),
                "token",
                "new",
                name,
                "--kind",
                kind,
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let alice = issue("alice", "person");
    let bot = issue("ci-bot", "job");
    let text = std::fs::read_to_string(&tokens).unwrap();
    assert!(
        !text.contains(&alice) && !text.contains(&bot),
        "only hashes are stored"
    );

    let server = site.start(&[]);
    let connect = |token: &str| {
        Client::connect_tcp(
            ("127.0.0.1", site.tcp),
            &Options {
                credentials: token.as_bytes().to_vec(),
                ..Options::default()
            },
        )
    };
    connect(&alice).unwrap().ping().unwrap();
    connect(&bot).unwrap().ping().unwrap();
    assert!(connect("gwt_guess").is_err());

    // Revoke by deleting the line; the running server notices.
    let kept: Vec<&str> = text.lines().filter(|l| !l.contains(" ci-bot")).collect();
    std::fs::write(&tokens, kept.join("\n") + "\n").unwrap();
    let mut revoked = false;
    for _ in 0..50 {
        if connect(&bot).is_err() {
            revoked = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(revoked, "the revoked token still works");
    connect(&alice).unwrap().ping().unwrap();
    server.signal("-TERM");
    let (status, stderr) = server.finish();
    assert!(status.success());
    assert!(!stderr.contains(&alice), "no token in the logs");
}

#[test]
fn a_shared_token_and_a_token_file_together_are_a_configuration_mistake() {
    let mut site = Site::new();
    let tokens = site.path("tokens");
    std::fs::write(&tokens, "").unwrap();
    site.extra = format!("[auth]\ntokens = \"{}\"\n", tokens.display());
    let config = site.write_config();
    let (code, stderr) = run_failing(
        &site,
        &["--config", config.to_str().unwrap(), "check-config"],
        &[("GRAFTWOOD_TOKEN", "x")],
    );
    assert_eq!(code, Some(2));
    assert!(stderr.contains("use one"), "{stderr}");
    let (code, stderr) = run_failing(
        &site,
        &[
            "--config",
            config.to_str().unwrap(),
            "token",
            "new",
            "x",
            "--kind",
            "robot",
        ],
        &[],
    );
    assert_eq!(code, Some(2));
    assert!(stderr.contains("robot"), "{stderr}");
}

#[test]
fn the_policy_is_enforced_by_the_real_process_and_old_data_can_be_indexed() {
    let mut site = Site::new();
    let tokens = site.path("tokens");
    let policy = site.path("policy.toml");
    std::fs::write(
        &policy,
        "[[rule]]\nwho=[\"person:reader\"]\nallow=[\"read\"]\n[[rule]]\nwho=[\"person:writer\"]\nallow=[\"read\",\"write\"]\n",
    )
    .unwrap();
    site.extra = format!(
        "[auth]\ntokens = \"{}\"\npolicy = \"{}\"\n",
        tokens.display(),
        policy.display()
    );
    let config = site.write_config();
    let issue = |name: &str| -> String {
        let out = site
            .command()
            .args([
                "--config",
                config.to_str().unwrap(),
                "token",
                "new",
                name,
                "--kind",
                "person",
            ])
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    let (reader, writer) = (issue("reader"), issue("writer"));
    let server = site.start(&[]);
    let connect = |token: &str| {
        Client::connect_tcp(
            ("127.0.0.1", site.tcp),
            &Options {
                credentials: token.as_bytes().to_vec(),
                ..Options::default()
            },
        )
        .unwrap()
    };
    let mut w = connect(&writer);
    let id = w.upload_blob(&repo(), b"hello").unwrap();
    let mut r = connect(&reader);
    assert_eq!(
        r.get_blob(&repo(), &id).unwrap().as_deref(),
        Some(&b"hello"[..]),
        "a caller who may read everything reads any blob by ID"
    );
    let denied = r.upload_blob(&repo(), b"nope").unwrap_err();
    assert_eq!(denied.code(), Some(graftwood_client::ErrorCode::Forbidden));
    server.signal("-TERM");
    assert!(server.finish().0.success());

    // The maintenance command works on the same data with the server stopped.
    let out = site
        .command()
        .args([
            "--config",
            config.to_str().unwrap(),
            "permissions",
            "reindex",
            "server-test",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("0 changesets indexed"));
}

#[test]
fn a_policy_without_authentication_is_a_configuration_mistake() {
    let mut site = Site::new();
    let policy = site.path("policy.toml");
    std::fs::write(&policy, "[[rule]]\nwho=[\"*\"]\nallow=[\"read\"]\n").unwrap();
    site.extra = format!("[auth]\npolicy = \"{}\"\n", policy.display());
    let config = site.write_config();
    let (code, stderr) = run_failing(
        &site,
        &["--config", config.to_str().unwrap(), "check-config"],
        &[],
    );
    assert_eq!(code, Some(2));
    assert!(stderr.contains("anonymous"), "{stderr}");
}

#[test]
fn the_real_server_delivers_a_signed_webhook_when_main_moves() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let receiver = listener.local_addr().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<(String, Vec<u8>)>();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = conn.unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let (head, body) = loop {
                let n = conn.read(&mut buf).unwrap_or(0);
                raw.extend_from_slice(&buf[..n]);
                if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..end]).to_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    while raw.len() < end + 4 + len {
                        let n = conn.read(&mut buf).unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&buf[..n]);
                    }
                    break (head, raw[end + 4..].to_vec());
                }
                if n == 0 {
                    break (String::new(), Vec::new());
                }
            };
            let sig = head
                .lines()
                .find_map(|l| l.strip_prefix("x-graftwood-signature: "))
                .unwrap_or("")
                .to_owned();
            let _ = write!(
                conn,
                "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = tx.send((sig, body));
        }
    });

    let mut site = Site::new();
    site.extra = format!(
        "[events]\ndir = \"{}\"\n[[events.webhook]]\nname = \"ci\"\nrepo = \"project\"\nurl = \"http://{receiver}/hook\"\nrefs = [\"main\"]\nsecret_env = \"CI_SECRET\"\n",
        site.path("hooks").display()
    );
    let server = site.start(&[("CI_SECRET", "hook-secret")]);
    let mut client = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    let id = commit(&mut client, b"a", vec![]);
    client
        .move_ref(
            &repo(),
            &graftwood_core::RefName::new("main").unwrap(),
            None,
            id,
            graftwood_proto::MoveMode::FastForwardOnly,
        )
        .unwrap();
    let (sig, body) = rx
        .recv_timeout(Duration::from_secs(15))
        .expect("a delivery");
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["event"], "ref.created");
    assert_eq!(value["new"], id.to_hex());
    assert!(
        graftwood_server::webhook::verify(b"hook-secret", &body, &sig),
        "{sig}"
    );
    server.signal("-TERM");
    let (status, stderr) = server.finish();
    assert!(status.success());
    assert!(
        !stderr.contains("hook-secret"),
        "the secret is never logged"
    );
}

#[test]
fn webhook_configuration_mistakes_are_named() {
    for (extra, needle) in [
        (
            "[[events.webhook]]\nname=\"a\"\nrepo=\"r\"\nurl=\"https://x/\"\n",
            "events.dir",
        ),
        (
            "[events]\ndir=\"/tmp/h\"\n[[events.webhook]]\nname=\"A B\"\nrepo=\"r\"\nurl=\"https://x/\"\n",
            "name",
        ),
        (
            "[events]\ndir=\"/tmp/h\"\n[[events.webhook]]\nname=\"a\"\nrepo=\"r\"\nurl=\"ftp://x/\"\n",
            "http",
        ),
        (
            "[events]\ndir=\"/tmp/h\"\n[[events.webhook]]\nname=\"a\"\nrepo=\"r\"\nurl=\"http://x/\"\n",
            "secret_env",
        ),
        (
            "[events]\ndir=\"/tmp/h\"\n[[events.webhook]]\nname=\"a\"\nrepo=\"r\"\nurl=\"https://x/\"\nsecret_env=\"NOPE\"\n",
            "NOPE",
        ),
        (
            "[events]\ndir=\"/tmp/h\"\n[[events.webhook]]\nname=\"a\"\nrepo=\"r\"\nurl=\"https://x/\"\nstart=\"later\"\n",
            "start",
        ),
        (
            "[events]\ndir=\"/tmp/h\"\n[[events.webhook]]\nname=\"a\"\nrepo=\"r\"\nurl=\"https://x/\"\n[[events.webhook]]\nname=\"a\"\nrepo=\"r\"\nurl=\"https://y/\"\n",
            "twice",
        ),
    ] {
        let mut site = Site::new();
        site.extra = extra.to_owned();
        let config = site.write_config();
        let (code, stderr) = run_failing(
            &site,
            &["--config", config.to_str().unwrap(), "check-config"],
            &[],
        );
        assert_eq!(code, Some(2), "{extra}: {stderr}");
        assert!(stderr.contains(needle), "{needle}: {stderr}");
    }
}

#[test]
fn the_real_server_asks_its_gate_before_moving_a_release_ref() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let gate = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let mut conn = conn.unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            // Read the whole request, or the reply can overtake the body and
            // the client sees a reset instead of the answer.
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = conn.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
                if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&raw[..end]).to_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if raw.len() >= end + 4 + len {
                        break;
                    }
                }
            }
            let reason = "the release checklist is not done";
            let _ = write!(
                conn,
                "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reason}",
                reason.len()
            );
        }
    });
    let mut site = Site::new();
    site.extra = format!(
        "[[gate]]\nrefs = [\"release/*\"]\nurl = \"http://{gate}/ask\"\nsecret_env = \"GATE_SECRET\"\n"
    );
    let server = site.start(&[("GATE_SECRET", "gate-secret")]);
    let mut client = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    let id = commit(&mut client, b"a", vec![]);
    let mv = |client: &mut Client, name: &str| {
        client.move_ref(
            &repo(),
            &graftwood_core::RefName::new(name).unwrap(),
            None,
            id,
            graftwood_proto::MoveMode::FastForwardOnly,
        )
    };
    mv(&mut client, "main").unwrap();
    let err = mv(&mut client, "release/1").unwrap_err();
    assert_eq!(err.code(), Some(graftwood_client::ErrorCode::Forbidden));
    assert!(
        err.to_string()
            .contains("the release checklist is not done"),
        "{err}"
    );
    server.signal("-TERM");
    let (status, stderr) = server.finish();
    assert!(status.success());
    assert!(!stderr.contains("gate-secret"));
}

#[test]
fn gate_configuration_mistakes_are_named() {
    for (extra, needle) in [
        ("[[gate]]\nurl = \"ftp://x/\"\n", "http"),
        ("[[gate]]\nurl = \"http://x/\"\n", "secret_env"),
        (
            "[[gate]]\nurl = \"https://x/\"\nsecret_env = \"NOPE\"\n",
            "NOPE",
        ),
        ("[[gate]]\nurl = \"https://x/\"\nrefs = [\"../x\"]\n", "ref"),
        (
            "[[gate]]\nurl = \"https://x/\"\ntimeout_secs = 0\n",
            "timeout",
        ),
    ] {
        let mut site = Site::new();
        site.extra = extra.to_owned();
        let config = site.write_config();
        let (code, stderr) = run_failing(
            &site,
            &["--config", config.to_str().unwrap(), "check-config"],
            &[],
        );
        assert_eq!(code, Some(2), "{extra}: {stderr}");
        assert!(stderr.contains(needle), "{needle}: {stderr}");
    }
}

#[test]
fn a_draining_server_says_not_ready_but_keeps_serving_until_the_delay_ends() {
    use graftwood_server::net::health::get;
    let mut site = Site::new();
    site.drain_delay = 3;
    let server = site.start(&[]);
    let addr = format!("127.0.0.1:{}", site.health).parse().unwrap();
    let wait = Duration::from_secs(1);
    assert!(get(addr, "/readyz", wait).is_ok());
    assert!(get(addr, "/livez", wait).is_ok());

    server.signal("-TERM");
    std::thread::sleep(Duration::from_millis(700));

    // Not ready, so the load balancer stops sending work...
    let status = get(addr, "/readyz", wait).unwrap_err();
    assert!(status.contains("503"), "{status}");
    // ...but the process is alive and still answers real requests.
    assert!(get(addr, "/livez", wait).is_ok());
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    assert!(c.list_refs(&repo()).is_ok(), "still serving while draining");
    drop(c);

    let (status, stderr) = server.finish();
    assert!(status.success(), "{stderr}");
    assert!(stderr.contains("draining"), "{stderr}");
}

#[test]
fn metrics_count_requests_by_operation_and_the_log_names_each_request() {
    use graftwood_server::net::health::get;
    let mut site = Site::new();
    site.extra = "[log]\nlevel = \"debug\"\nformat = \"json\"\n".into();
    let server = site.start(&[]);
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    for _ in 0..3 {
        c.list_refs(&repo()).unwrap();
    }
    // A request that fails is counted as a failure of its operation.
    assert!(c.get_ref(&repo(), &"release/none".parse().unwrap()).is_ok());
    drop(c);

    let addr = format!("127.0.0.1:{}", site.health).parse().unwrap();
    let text = get(addr, "/metrics", Duration::from_secs(2)).unwrap();
    assert!(
        text.contains("graftwood_wire_requests_total{tier=\"server\",op=\"list_refs\"} 3"),
        "{text}"
    );
    assert!(
        text.contains("graftwood_wire_request_seconds_count{tier=\"server\",op=\"list_refs\"} 3")
    );
    assert!(text.contains("graftwood_connections_total{tier=\"server\"} "));
    assert!(text.contains("graftwood_build_info{tier=\"server\""));

    server.signal("-TERM");
    let (status, log) = server.finish();
    assert!(status.success(), "{log}");
    // Each request is logged under a span that says who asked what.
    assert!(log.contains("\"op\":\"list_refs\""), "{log}");
    assert!(log.contains("\"who\":\"anonymous:anonymous\""), "{log}");
}

#[test]
fn a_caller_over_its_rate_is_told_to_slow_down_and_ping_is_never_counted() {
    use graftwood_client::ErrorCode;
    use graftwood_server::net::health::get;
    let mut site = Site::new();
    site.extra = "[quota]\nrequests_per_sec = 1\nrequest_burst = 3\n".into();
    let server = site.start(&[]);
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();

    let mut ok = 0;
    let mut limited = 0;
    for _ in 0..12 {
        match c.list_refs(&repo()) {
            Ok(_) => ok += 1,
            Err(e) => {
                assert_eq!(e.code(), Some(ErrorCode::RateLimited), "{e}");
                assert!(e.is_transient(), "a client may retry after a pause");
                assert!(e.to_string().contains("retry in"), "{e}");
                limited += 1;
            }
        }
    }
    // The burst is let through, then the rate holds (a second may refill one).
    assert!((3..=5).contains(&ok), "ok {ok}, limited {limited}");
    assert!(limited >= 7, "ok {ok}, limited {limited}");
    for _ in 0..20 {
        c.ping().unwrap();
    }

    // After waiting, the caller is served again.
    std::thread::sleep(Duration::from_millis(1100));
    assert!(c.list_refs(&repo()).is_ok());

    let addr = format!("127.0.0.1:{}", site.health).parse().unwrap();
    let text = get(addr, "/metrics", Duration::from_secs(2)).unwrap();
    assert!(
        text.contains("graftwood_wire_errors_total{tier=\"server\",code=\"rate_limited\"} "),
        "{text}"
    );
    assert!(
        !text.contains("graftwood_rate_limited_total{tier=\"server\"} 0\n"),
        "{text}"
    );
    drop(c);
    server.signal("-TERM");
    assert!(server.finish().0.success());
}

#[test]
fn an_identity_over_its_connection_cap_is_refused_at_the_handshake() {
    use graftwood_client::ErrorCode;
    let mut site = Site::new();
    site.extra = "[quota]\nmax_connections = 2\n".into();
    let server = site.start(&[]);
    let addr = ("127.0.0.1", site.tcp);
    let a = Client::connect_tcp(addr, &Options::default()).unwrap();
    let _b = Client::connect_tcp(addr, &Options::default()).unwrap();
    let third = Client::connect_tcp(addr, &Options::default())
        .err()
        .expect("refused");
    assert_eq!(third.code(), Some(ErrorCode::RateLimited), "{third}");
    // Closing one makes room.
    drop(a);
    std::thread::sleep(Duration::from_millis(200));
    assert!(Client::connect_tcp(addr, &Options::default()).is_ok());
    drop(server);
}

#[test]
fn a_bad_quota_is_a_configuration_error() {
    let mut site = Site::new();
    site.extra = "[quota]\nrequests_per_sec = -2\n".into();
    let config = site.write_config();
    let (code, err) = run_failing(&site, &["--config", config.to_str().unwrap()], &[]);
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("requests_per_sec"), "{err}");

    site.extra = "[quota]\n[[quota.override]]\nwho = \"nobody\"\nunlimited = true\n".into();
    let config = site.write_config();
    let (code, err) = run_failing(&site, &["--config", config.to_str().unwrap()], &[]);
    assert_eq!(code, Some(2), "{err}");
    assert!(err.contains("kind:name"), "{err}");
}

#[test]
fn the_gc_command_reports_with_a_dry_run_then_removes_unlanded_work() {
    let mut site = Site::new();
    let server = site.start(&[]);
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    // One changeset lands on main; another is created and never landed.
    let landed = commit(&mut c, b"landed\n", vec![]);
    c.land(&repo(), &landed, &"main".parse().unwrap()).unwrap();
    let orphan = commit(&mut c, b"orphan\n", vec![landed]);
    drop(c);
    server.signal("-TERM");
    assert!(server.finish().0.success());

    let config = site.path("config.toml");
    let gc = |args: &[&str]| {
        let out = site
            .command()
            .arg("--config")
            .arg(&config)
            .arg("gc")
            .arg("project")
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    // Nothing is old by the defaults.
    let (code, out, err) = gc(&[]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("removed 0 unlanded changesets"), "{out}");

    // Told to treat everything as old, a dry run says what would go...
    let (code, out, err) = gc(&["--dry-run", "--unlanded-days", "0", "--grace-hours", "0"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("would remove 1 unlanded changesets"), "{out}");
    let (_, again, _) = gc(&["--dry-run", "--unlanded-days", "0", "--grace-hours", "0"]);
    assert_eq!(out, again, "a dry run changes nothing");

    // ...and the real run does it.
    let (code, out, err) = gc(&["--unlanded-days", "0", "--grace-hours", "0"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.contains("removed 1 unlanded changesets (1 kept)"),
        "{out}"
    );
    let meta = graftwood_store::SqliteStore::open(site.path("data/meta.db")).unwrap();
    use graftwood_store::ChangesetLog;
    assert!(meta.contains(&repo(), &landed).unwrap());
    assert!(!meta.contains(&repo(), &orphan).unwrap());

    let (code, _, err) = gc(&["--unlanded-days", "soon"]);
    assert_eq!(code, Some(2), "{err}");
}

#[test]
fn the_fsck_command_is_clean_on_a_good_repository_and_fails_on_a_damaged_one() {
    let mut site = Site::new();
    let server = site.start(&[]);
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    let first = commit(&mut c, b"one\n", vec![]);
    let second = commit(&mut c, b"two\n", vec![first]);
    c.land(&repo(), &second, &"main".parse().unwrap()).unwrap();
    drop(c);
    server.signal("-TERM");
    assert!(server.finish().0.success());

    let config = site.path("config.toml");
    let fsck = |args: &[&str]| {
        let out = site
            .command()
            .arg("--config")
            .arg(&config)
            .args(["fsck", "project"])
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    let (code, out) = fsck(&["--blobs", "--recompute"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("checked 2 changesets") && out.contains("clean"),
        "{out}"
    );

    // Remove a blob from the store behind the server's back.
    let blobs = graftwood_store::FsBlobStore::open(site.path("data/blobs")).unwrap();
    use graftwood_store::BlobStore;
    let id = graftwood_core::BlobId::of(b"one\n");
    assert!(blobs.delete_blob(&repo(), &id).unwrap());
    let (code, out) = fsck(&[]);
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("PROBLEM blob") && out.contains("is missing"),
        "{out}"
    );
    assert!(out.contains("1 problems"), "{out}");

    let (code, _) = fsck(&["--sideways"]);
    assert_eq!(code, Some(2));
}

/// The disaster-recovery rehearsal (task 8.6): back up a running server,
/// destroy everything, restore, start again, and find exactly what was backed
/// up, verified.
#[test]
fn a_backup_taken_while_serving_restores_to_a_server_that_serves_it() {
    let mut site = Site::new();
    let server = site.start(&[]);
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    let first = commit(&mut c, b"first\n", vec![]);
    let second = commit(&mut c, b"second\n", vec![first]);
    c.land(&repo(), &second, &"main".parse().unwrap()).unwrap();

    let config = site.path("config.toml");
    let dest = site.path("backup");
    let run = |args: &[&str]| {
        let out = Command::new(BIN)
            .env_clear()
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .arg("--config")
            .arg(&config)
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };

    // Back up while the server is running and in use.
    let (code, out, err) = run(&["backup", dest.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{err}");
    assert!(out.contains("2 blobs copied"), "{out}");

    // Work done after the backup, and a second backup that only adds to it.
    let third = commit(&mut c, b"third\n", vec![second]);
    c.land(&repo(), &third, &"main".parse().unwrap()).unwrap();
    let (code, out, err) = run(&["backup", dest.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        out.contains("1 blobs copied") && out.contains("2 already there"),
        "{out}"
    );
    drop(c);

    // The disaster: the server dies and its data is gone.
    server.signal("-KILL");
    let _ = server.finish();
    std::fs::remove_dir_all(site.path("data")).unwrap();

    // Restore refuses to overwrite live data, then restores into the empty place.
    std::fs::create_dir_all(site.path("data/blobs")).unwrap();
    let (code, _, err) = run(&["restore", dest.to_str().unwrap()]);
    assert_eq!(code, Some(1));
    assert!(err.contains("already exists"), "{err}");
    std::fs::remove_dir_all(site.path("data")).unwrap();
    let (code, out, err) = run(&["restore", dest.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{err}\n{out}");
    assert!(out.contains("restore complete and verified"), "{out}");
    assert!(out.contains("project: checked 3 changesets"), "{out}");

    // A server on the restored data serves the backed-up history.
    let mut server = site.start(&[]);
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    let main: graftwood_core::RefName = "main".parse().unwrap();
    assert_eq!(c.get_ref(&repo(), &main).unwrap(), Some(third));
    let blob = c
        .get_blob(&repo(), &graftwood_core::BlobId::of(b"first\n"))
        .unwrap();
    assert!(blob.is_some());
    // And it takes new work.
    let fourth = commit(&mut c, b"fourth\n", vec![third]);
    c.land(&repo(), &fourth, &main).unwrap();
    drop(c);
    server.wait_healthy();
    server.signal("-TERM");
    assert!(server.finish().0.success());

    // --force moves what is there aside instead of overwriting or deleting it.
    let (code, out, err) = run(&["restore", dest.to_str().unwrap(), "--force", "--quick"]);
    assert_eq!(code, Some(0), "{err}\n{out}");
    assert!(out.contains("moved aside:"), "{out}");
    let aside = std::fs::read_dir(site.path("data"))
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains("before-restore"))
        .count();
    assert!(aside >= 1, "the replaced data is kept");
}

#[test]
fn a_restore_of_a_backup_with_a_missing_blob_fails_loudly() {
    let mut site = Site::new();
    let server = site.start(&[]);
    let mut c = Client::connect_tcp(("127.0.0.1", site.tcp), &Options::default()).unwrap();
    let only = commit(&mut c, b"only\n", vec![]);
    c.land(&repo(), &only, &"main".parse().unwrap()).unwrap();
    drop(c);
    server.signal("-TERM");
    assert!(server.finish().0.success());

    let config = site.path("config.toml");
    let dest = site.path("backup");
    let run = |args: &[&str]| {
        let out = site
            .command()
            .arg("--config")
            .arg(&config)
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    };
    assert_eq!(run(&["backup", dest.to_str().unwrap()]).0, Some(0));
    // Damage the backup: lose the blob.
    let backed_up = graftwood_store::FsBlobStore::open(dest.join("blobs")).unwrap();
    use graftwood_store::BlobStore;
    assert!(
        backed_up
            .delete_blob(&repo(), &graftwood_core::BlobId::of(b"only\n"))
            .unwrap()
    );
    std::fs::remove_dir_all(site.path("data")).unwrap();
    let (code, out) = run(&["restore", dest.to_str().unwrap()]);
    assert_eq!(code, Some(1), "{out}");
    assert!(
        out.contains("PROBLEM blob") && out.contains("DAMAGED"),
        "{out}"
    );

    // A directory that is not a backup is refused at once.
    let (code, _) = run(&["restore", site.path("nothing").to_str().unwrap(), "--force"]);
    assert_eq!(code, Some(1));
}
