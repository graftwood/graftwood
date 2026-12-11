//! `gw` against a server that requires tokens: login, whoami, logout, the credentials file, and the
//! rule that a token goes only to the origin it belongs to.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use graftwood_server::{Server, ServerConfig, TokenAction, TokenKind, run_command};

const BINARY: &str = env!("CARGO_BIN_EXE_gw");

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gwa-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn token(file: &Path, principal: &str, scopes: &[&str]) -> String {
    let action = TokenAction::Create {
        file: file.to_owned(),
        principal: principal.to_owned(),
        kind: TokenKind::Agent,
        scope: scopes.iter().map(|scope| (*scope).to_owned()).collect(),
        path: Vec::new(),
        expires: "1d".to_owned(),
    };
    let mut out = Vec::new();
    run_command(&graftwood_server::Command::Tokens { action }, &mut out).unwrap();
    String::from_utf8(out).unwrap().trim().to_owned()
}

/// A server that requires tokens, with an admin token, and a home for `gw` to keep credentials in.
struct World {
    base: String,
    admin: String,
    home: PathBuf,
}

fn world(name: &str) -> World {
    let home = scratch(name);
    let file = home.join("tokens.json");
    let admin = token(&file, "admin", &["read", "write", "land:*"]);
    let config = ServerConfig::new("127.0.0.1:0".parse().unwrap()).with_tokens_file(&file);
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = Server::bind(&config).await.unwrap();
            sender.send(server.local_addr()).unwrap();
            server.serve(std::future::pending()).await.unwrap();
        });
    });
    World {
        base: format!("http://{}", receiver.recv().unwrap()),
        admin,
        home,
    }
}

impl World {
    /// Runs `gw` in `cwd` with this world's config home, no ambient server or token, feeding `stdin`.
    fn gw(&self, cwd: &Path, args: &[&str], stdin: &str, env: &[(&str, &str)]) -> Output {
        let mut child = Command::new(BINARY)
            .current_dir(cwd)
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env_remove("GRAFTWOOD_SERVER")
            .env_remove("GRAFTWOOD_TOKEN")
            .envs(env.iter().copied())
            .arg("--no-daemon")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn credentials(&self) -> PathBuf {
        self.home
            .join("config")
            .join("graftwood")
            .join("credentials")
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).unwrap()
}

#[test]
fn login_stores_a_token_for_its_server_and_later_commands_send_it() {
    let world = world("login");
    let server = ["--server", world.base.as_str()];
    let args = |rest: &[&'static str]| -> Vec<String> {
        server
            .iter()
            .map(|s| (*s).to_owned())
            .chain(rest.iter().map(|s| (*s).to_owned()))
            .collect()
    };
    let run = |rest: &[&'static str], stdin: &str| {
        let owned = args(rest);
        let borrowed: Vec<&str> = owned.iter().map(String::as_str).collect();
        world.gw(&world.home, &borrowed, stdin, &[])
    };

    // Without a token the server's refusal says what to do.
    let refused = run(&["whoami"], "");
    assert!(!refused.status.success());
    let message = text(&refused.stderr);
    assert!(
        message.contains("Unauthenticated") && message.contains("gw login"),
        "{message}"
    );

    // A token the server does not accept is not stored.
    let bad = run(&["login"], "gw1_not-a-real-token\n");
    assert!(!bad.status.success());
    assert!(!world.credentials().exists(), "nothing was stored");
    let empty = run(&["login"], "\n");
    assert!(!empty.status.success());
    assert!(text(&empty.stderr).contains("no token on standard input"));

    // The real one is.
    let done = run(&["login"], &format!("{}\n", world.admin));
    assert!(done.status.success(), "{}", text(&done.stderr));
    assert!(
        text(&done.stdout).contains("logged in to") && text(&done.stdout).contains("admin (agent)")
    );
    assert!(
        !text(&done.stdout).contains(&world.admin),
        "the token is never printed"
    );
    let stored = std::fs::read_to_string(world.credentials()).unwrap();
    assert!(stored.contains(&world.admin) && stored.contains(&world.base));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(world.credentials())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // Later commands send it, with no flag or variable for the token.
    let who = run(&["whoami"], "");
    assert!(who.status.success(), "{}", text(&who.stderr));
    assert!(text(&who.stdout).contains("admin (agent); scopes read, write, land:*"));
    let json = run(&["--json", "whoami"], "");
    let value: serde_json::Value = serde_json::from_str(text(&json.stdout).trim()).unwrap();
    assert_eq!(value["principal"]["id"], "admin");
    assert_eq!(
        value["scopes"],
        serde_json::json!(["read", "write", "land:*"])
    );

    // The working loop works: import, clone, commit, blame, from a working copy whose own config
    // names the server, so the token comes from the file by origin.
    let source = world.home.join("source");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("a.txt"), "one\ntwo\n").unwrap();
    let imported = world.gw(&source, &["--server", &world.base, "import", "."], "", &[]);
    assert!(imported.status.success(), "{}", text(&imported.stderr));
    let copy = world.home.join("copy");
    let cloned = world.gw(
        &world.home,
        &["--server", &world.base, "clone", copy.to_str().unwrap()],
        "",
        &[],
    );
    assert!(cloned.status.success(), "{}", text(&cloned.stderr));
    std::fs::write(copy.join("a.txt"), "one\nTWO\n").unwrap();
    let committed = world.gw(&copy, &["commit", "-m", "shout"], "", &[]);
    assert!(committed.status.success(), "{}", text(&committed.stderr));
    let blamed = world.gw(&copy, &["blame", "a.txt"], "", &[]);
    assert!(
        blamed.status.success() && text(&blamed.stdout).lines().count() == 2,
        "{}",
        text(&blamed.stderr)
    );

    // Logging out removes it, and the server refuses again.
    let out = run(&["logout"], "");
    assert!(text(&out.stdout).contains("logged out of"));
    assert!(!run(&["whoami"], "").status.success());
    assert!(text(&run(&["logout"], "").stdout).contains("no token was stored"));
}

#[cfg(unix)]
#[test]
fn a_credentials_file_other_users_can_read_stops_every_command() {
    use std::os::unix::fs::PermissionsExt;
    let world = world("mode");
    let done = world.gw(
        &world.home,
        &["--server", &world.base, "login"],
        &format!("{}\n", world.admin),
        &[],
    );
    assert!(done.status.success());
    std::fs::set_permissions(world.credentials(), std::fs::Permissions::from_mode(0o644)).unwrap();
    let who = world.gw(&world.home, &["--server", &world.base, "whoami"], "", &[]);
    assert!(!who.status.success());
    let message = text(&who.stderr);
    assert!(message.contains("chmod 600"), "{message}");
    let json = world.gw(
        &world.home,
        &["--json", "--server", &world.base, "whoami"],
        "",
        &[],
    );
    let error: serde_json::Value = serde_json::from_str(text(&json.stderr).trim()).unwrap();
    assert_eq!(error["error"]["code"], "Credentials");
}

/// A TCP server that records every byte it is sent and answers each request `401`.
fn recorder() -> (String, Arc<Mutex<Vec<u8>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let sink = Arc::clone(&sink);
            std::thread::spawn(move || {
                let mut buffer = [0_u8; 8192];
                stream
                    .set_read_timeout(Some(Duration::from_millis(500)))
                    .ok();
                if let Ok(read) = stream.read(&mut buffer)
                    && read > 0
                {
                    sink.lock().unwrap().extend_from_slice(&buffer[..read]);
                    let body = r#"{"code":"Unauthenticated","message":"no"}"#;
                    let _ = write!(
                        stream,
                        "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }
            });
        }
    });
    (url, seen)
}

#[test]
fn a_token_goes_only_to_the_origin_it_belongs_to() {
    let world = world("origin");
    // A working copy of the real server, with the admin token stored for the real origin.
    let done = world.gw(
        &world.home,
        &["--server", &world.base, "login"],
        &format!("{}\n", world.admin),
        &[],
    );
    assert!(done.status.success());
    let source = world.home.join("source");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("a.txt"), "x\n").unwrap();
    assert!(
        world
            .gw(&source, &["--server", &world.base, "import", "."], "", &[])
            .status
            .success()
    );
    let copy = world.home.join("copy");
    assert!(
        world
            .gw(
                &world.home,
                &["--server", &world.base, "clone", copy.to_str().unwrap()],
                "",
                &[]
            )
            .status
            .success()
    );

    // The working copy's config is copied somewhere else: it now names a host that is not the server.
    let (evil, seen) = recorder();
    let set = world.gw(&copy, &["remote", "set", &evil], "", &[]);
    assert!(set.status.success(), "{}", text(&set.stderr));

    // Neither the stored token nor one in the environment goes to it.
    let secret = "gw1_SECRETFROMTHEENVIRONMENT0000000000000000000";
    let update = world.gw(&copy, &["update"], "", &[("GRAFTWOOD_TOKEN", secret)]);
    assert!(!update.status.success());
    std::thread::sleep(Duration::from_millis(300));
    let recorded = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    assert!(
        recorded.contains("GET /v1/"),
        "the recorder saw the request: {recorded:?}"
    );
    assert!(
        !recorded.to_ascii_lowercase().contains("authorization"),
        "{recorded}"
    );
    assert!(!recorded.contains(&world.admin) && !recorded.contains(secret));

    // A server the user names is sent the environment's token.
    seen.lock().unwrap().clear();
    let named = world.gw(
        &copy,
        &["--server", &evil, "update"],
        "",
        &[("GRAFTWOOD_TOKEN", secret)],
    );
    assert!(!named.status.success());
    std::thread::sleep(Duration::from_millis(300));
    let recorded = String::from_utf8_lossy(&seen.lock().unwrap()).into_owned();
    assert!(recorded.contains(&format!("Bearer {secret}")), "{recorded}");
    assert!(
        !recorded.contains(&world.admin),
        "the stored token is for another origin"
    );
}

#[test]
fn login_and_logout_need_a_home_to_keep_a_token_in() {
    let world = world("nohome");
    let run = |args: &[&str], stdin: &str| {
        let mut child = Command::new(BINARY)
            .current_dir(&world.home)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("HOME")
            .env_remove("GRAFTWOOD_SERVER")
            .env_remove("GRAFTWOOD_TOKEN")
            .arg("--no-daemon")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let login = run(
        &["--server", &world.base, "login"],
        &format!("{}\n", world.admin),
    );
    assert!(!login.status.success());
    assert!(
        text(&login.stderr).contains("no home directory"),
        "{}",
        text(&login.stderr)
    );
    let logout = run(&["--server", &world.base, "logout"], "");
    assert!(!logout.status.success());
    assert!(text(&logout.stderr).contains("no home directory"));
    // `GRAFTWOOD_TOKEN` still works without a home, for a server the user named.
    let who = Command::new(BINARY)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("HOME")
        .env("GRAFTWOOD_SERVER", &world.base)
        .env("GRAFTWOOD_TOKEN", &world.admin)
        .args(["--no-daemon", "whoami"])
        .output()
        .unwrap();
    assert!(who.status.success(), "{}", text(&who.stderr));
}

#[test]
fn a_repository_under_a_path_gets_the_token_stored_for_it_or_for_its_host_and_nothing_else() {
    let world = world("prefix");
    let (host, seen) = recorder();
    let credentials = world.credentials();
    std::fs::create_dir_all(credentials.parent().unwrap()).unwrap();
    let entries = serde_json::json!({ "tokens": {
        host.clone(): "gw1_HOSTWIDE",
        format!("{host}/acme/demo"): "gw1_DEMOONLY",
        "http://127.0.0.1:1": "gw1_ELSEWHERE",
    }});
    std::fs::write(&credentials, entries.to_string()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&credentials, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let sent = |repository: &str| {
        seen.lock().unwrap().clear();
        let server = format!("{host}{repository}");
        let _ = world.gw(&world.home, &["--server", &server, "whoami"], "", &[]);
        std::thread::sleep(Duration::from_millis(300));
        String::from_utf8_lossy(&seen.lock().unwrap()).into_owned()
    };
    // The request goes under the repository's prefix, with the token stored for that repository.
    let demo = sent("/acme/demo");
    assert!(demo.contains("GET /acme/demo/v1/whoami"), "{demo}");
    assert!(
        demo.contains("Bearer gw1_DEMOONLY") && !demo.contains("HOSTWIDE"),
        "{demo}"
    );
    // A sibling repository, and one whose name merely starts the same, get the host's token.
    for other in ["/acme/other", "/acme/demo2", "/zed/repo", ""] {
        let request = sent(other);
        assert!(
            request.contains("Bearer gw1_HOSTWIDE"),
            "{other}: {request}"
        );
        assert!(
            !request.contains("DEMOONLY") && !request.contains("ELSEWHERE"),
            "{other}: {request}"
        );
    }
}

#[test]
fn logging_out_of_a_repository_removes_the_hosts_token_that_would_have_been_sent_and_says_so() {
    let world = world("logout-prefix");
    let credentials = world.credentials();
    std::fs::create_dir_all(credentials.parent().unwrap()).unwrap();
    let key = world.base.clone();
    std::fs::write(
        &credentials,
        serde_json::json!({"tokens": {key.clone(): "gw1_HOSTWIDE"}}).to_string(),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&credentials, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    let repository = format!("{}/acme/demo", world.base);
    let out = world.gw(&world.home, &["--server", &repository, "logout"], "", &[]);
    let said = text(&out.stdout);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        said.contains("logged out of") && said.contains(&format!("the token was stored for {key}")),
        "{said}"
    );
    assert!(
        !std::fs::read_to_string(&credentials)
            .unwrap()
            .contains("HOSTWIDE")
    );
    let again = world.gw(&world.home, &["--server", &repository, "logout"], "", &[]);
    assert!(text(&again.stdout).contains("no token was stored"));
}
