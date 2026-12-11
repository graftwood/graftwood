//! A server started with a tokens file, over real HTTP: who is refused, who is allowed, and what a
//! token cannot learn or do. The route table is checked against rules written here from the spec,
//! not read from the server's.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use graftwood_core::{
    Change, ChangesetInfo, CreateChangeset, EntryKind, FrameWriter, LandRequest, ObjectId,
    ObjectKind, RepoPath, UpdateRef, WhoAmI, object_id,
};
use graftwood_server::{Command, Server, ServerConfig, TokenAction, TokenKind, run_command};
use serde_json::Value;

/// A scratch directory and the tokens file in it.
struct Setup {
    file: PathBuf,
    base: String,
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gw-auth-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Creates a token in `file` and returns it.
fn token(file: &Path, principal: &str, scopes: &[&str], paths: &[&str], expires: &str) -> String {
    let action = TokenAction::Create {
        file: file.to_owned(),
        principal: principal.to_owned(),
        kind: TokenKind::Agent,
        scope: scopes.iter().map(|scope| (*scope).to_owned()).collect(),
        path: paths.iter().map(|path| (*path).to_owned()).collect(),
        expires: expires.to_owned(),
    };
    let mut out = Vec::new();
    run_command(&Command::Tokens { action }, &mut out).unwrap();
    String::from_utf8(out).unwrap().trim().to_owned()
}

/// Starts a closed server over a tokens file that holds one admin token, which is returned.
fn start(name: &str) -> (Setup, String) {
    let dir = scratch(name);
    let file = dir.join("tokens.json");
    let admin = token(&file, "admin", &["read", "write", "land:*"], &[], "30d");
    let (sender, receiver) = std::sync::mpsc::channel();
    let config = ServerConfig::new("127.0.0.1:0".parse().unwrap()).with_tokens_file(&file);
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = Server::bind(&config).await.unwrap();
            sender.send(server.local_addr()).unwrap();
            server.serve(std::future::pending()).await.unwrap();
        });
    });
    let base = format!("http://{}", receiver.recv().unwrap());
    (Setup { file, base }, admin)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into()
}

/// What came back: the status, the `WWW-Authenticate` header, and the body as text.
struct Answer {
    status: u16,
    text: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or(Value::Null)
    }

    fn code(&self) -> String {
        self.json()["code"].as_str().unwrap_or_default().to_owned()
    }
}

fn call(method: &str, url: &str, token: Option<&str>, body: Option<&[u8]>) -> Answer {
    let mut builder = ureq::http::Request::builder().method(method).uri(url);
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder.body(body.unwrap_or_default().to_vec()).unwrap();
    let mut response = agent().run(request).unwrap();
    Answer {
        status: response.status().as_u16(),
        text: response.body_mut().read_to_string().unwrap(),
    }
}

fn get(setup: &Setup, path: &str, token: Option<&str>) -> Answer {
    call("GET", &format!("{}{path}", setup.base), token, None)
}

fn post(setup: &Setup, path: &str, token: Option<&str>, body: &impl serde::Serialize) -> Answer {
    let bytes = serde_json::to_vec(body).unwrap();
    call(
        "POST",
        &format!("{}{path}", setup.base),
        token,
        Some(&bytes),
    )
}

fn upload(setup: &Setup, token: &str, bytes: &[u8]) -> ObjectId {
    let id = object_id(ObjectKind::Blob, bytes);
    let mut frames = FrameWriter::new();
    frames.push(id, bytes);
    let answer = call(
        "POST",
        &format!("{}/v1/blobs", setup.base),
        Some(token),
        Some(&frames.finish()),
    );
    assert_eq!(answer.status, 200, "{}", answer.text);
    id
}

fn changeset(setup: &Setup, token: &str, parents: Vec<ObjectId>, path: &str) -> Answer {
    let blob = upload(setup, token, path.as_bytes());
    let change = Change::Upsert {
        path: RepoPath::new(path).unwrap(),
        kind: EntryKind::File,
        blob,
    };
    post(
        setup,
        "/v1/changesets",
        Some(token),
        &CreateChangeset::new(parents, vec![change], "agent", format!("add {path}")),
    )
}

fn info(answer: &Answer) -> ChangesetInfo {
    assert_eq!(answer.status, 200, "{}", answer.text);
    serde_json::from_str(&answer.text).unwrap()
}

#[test]
fn every_route_but_the_health_check_and_the_version_refuses_a_caller_with_no_valid_token() {
    let (setup, admin) = start("refuse");
    let expired = token(&setup.file, "short", &["read"], &[], "1s");
    let revoked = token(&setup.file, "gone", &["read"], &[], "30d");
    let mut out = Vec::new();
    let revoke = TokenAction::Revoke {
        file: setup.file.clone(),
        id: None,
        principal: Some("gone".to_owned()),
    };
    run_command(&Command::Tokens { action: revoke }, &mut out).unwrap();
    std::thread::sleep(Duration::from_millis(2200));

    assert_eq!(get(&setup, "/healthz", None).status, 200);
    assert_eq!(get(&setup, "/v1/version", None).status, 200);
    let routes: [(&str, &str); 6] = [
        ("GET", "/v1/refs"),
        ("GET", "/v1/log?from=00"),
        ("GET", "/v1/whoami"),
        ("POST", "/v1/blobs"),
        ("POST", "/v1/land"),
        ("POST", "/v1/objects"),
    ];
    let wrong_scheme = format!("Basic {admin}");
    let bearer_only = "Bearer ".to_owned();
    let credentials: [Option<(&str, String)>; 8] = [
        None,
        Some(("authorization", wrong_scheme)),
        Some(("authorization", bearer_only)),
        Some(("authorization", "Bearer not-a-token".to_owned())),
        Some(("authorization", format!("Bearer {admin}x"))),
        Some(("authorization", format!("Bearer {expired}"))),
        Some(("authorization", format!("Bearer {revoked}"))),
        Some((
            "authorization",
            "Bearer gw1_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".to_owned(),
        )),
    ];
    for (method, path) in routes {
        for credential in &credentials {
            let mut builder = ureq::http::Request::builder()
                .method(method)
                .uri(format!("{}{path}", setup.base));
            if let Some((name, value)) = credential {
                builder = builder.header(*name, value);
            }
            let mut response = agent()
                .run(builder.body(Vec::<u8>::new()).unwrap())
                .unwrap();
            assert_eq!(
                response.status().as_u16(),
                401,
                "{method} {path} with {credential:?}"
            );
            assert_eq!(
                response
                    .headers()
                    .get("www-authenticate")
                    .unwrap()
                    .to_str()
                    .unwrap(),
                "Bearer"
            );
            let body: Value = response.body_mut().read_json().unwrap();
            assert_eq!(body["code"], "Unauthenticated");
            // One message for every reason, so a caller learns nothing about which tokens exist.
            assert_eq!(body["message"], "the token is missing or not valid");
        }
    }
}

/// What the spec says each route needs, written out here: `None` is any valid token.
fn needs(method: &str, path: &str) -> Option<&'static str> {
    match (method, path) {
        ("GET", "/v1/whoami") => None,
        (
            "POST",
            "/v1/blobs" | "/v1/changesets" | "/v1/changesets/chain" | "/v1/rebase" | "/v1/revert",
        ) => Some("write"),
        ("POST", "/v1/refs/main" | "/v1/land") => Some("land"),
        _ => Some("read"),
    }
}

#[test]
fn a_model_of_the_spec_agrees_with_the_server_for_every_route_and_scope_set() {
    let (setup, _) = start("table");
    let zero = "0".repeat(64);
    let routes: Vec<(&str, String)> = vec![
        ("GET", "/v1/whoami".into()),
        ("GET", "/v1/refs".into()),
        ("GET", "/v1/refs/main".into()),
        ("GET", format!("/v1/log?from={zero}")),
        (
            "GET",
            format!("/v1/ancestry/is-ancestor?ancestor={zero}&descendant={zero}"),
        ),
        ("GET", format!("/v1/ancestry/merge-base?a={zero}&b={zero}")),
        ("GET", format!("/v1/changesets/{zero}")),
        ("GET", format!("/v1/changesets/{zero}/stat/a.txt")),
        ("GET", format!("/v1/changesets/{zero}/tree")),
        ("GET", format!("/v1/changesets/{zero}/tree/dir")),
        ("GET", format!("/v1/changesets/{zero}/files/a.txt")),
        ("GET", format!("/v1/changesets/{zero}/blame/a.txt")),
        ("POST", "/v1/objects".into()),
        ("POST", "/v1/diff".into()),
        ("POST", "/v1/blobs".into()),
        ("POST", "/v1/changesets".into()),
        ("POST", "/v1/changesets/chain".into()),
        ("POST", "/v1/rebase".into()),
        ("POST", "/v1/revert".into()),
        ("POST", "/v1/refs/main".into()),
        ("POST", "/v1/land".into()),
    ];
    let sets: [&[&str]; 8] = [
        &["read"],
        &["write"],
        &["land:main"],
        &["read", "write"],
        &["read", "land:release/*"],
        &["write", "land:*"],
        &["read", "write", "land:main"],
        &["land:release/*", "land:main"],
    ];
    for (n, scopes) in sets.iter().enumerate() {
        let name = format!("t{n}");
        let secret = token(&setup.file, &name, scopes, &[], "30d");
        // A token created while the server runs is accepted within the reload interval.
        let deadline = Instant::now() + Duration::from_secs(3);
        while get(&setup, "/v1/whoami", Some(&secret)).status != 200 {
            assert!(Instant::now() < deadline, "{scopes:?} was never accepted");
            std::thread::sleep(Duration::from_millis(100));
        }
        for (method, path) in &routes {
            let bare = path.split('?').next().unwrap();
            let allowed = match needs(method, bare) {
                None => true,
                Some("read") => scopes.contains(&"read"),
                Some("write") => scopes.contains(&"write"),
                Some(_) => scopes.iter().any(|scope| scope.starts_with("land:")),
            };
            let answer = call(
                method,
                &format!("{}{path}", setup.base),
                Some(&secret),
                (*method == "POST").then_some(b"{}".as_slice()),
            );
            if allowed {
                assert_ne!(
                    answer.status, 403,
                    "{scopes:?} {method} {path}: {}",
                    answer.text
                );
                assert_ne!(answer.status, 401, "{scopes:?} {method} {path}");
            } else {
                assert_eq!(
                    answer.status, 403,
                    "{scopes:?} {method} {path}: {}",
                    answer.text
                );
                assert_eq!(answer.code(), "PermissionDenied");
            }
        }
    }
}

#[test]
fn a_land_scope_covers_the_refs_its_pattern_names_and_no_others() {
    let (setup, admin) = start("land");
    let root = info(&changeset(&setup, &admin, vec![], "root.txt")).id;
    let move_ref = |secret: &str, name: &str, expected: Option<ObjectId>, new: ObjectId| {
        post(
            &setup,
            &format!("/v1/refs/{name}"),
            Some(secret),
            &UpdateRef::new(expected, new),
        )
    };
    let exact = token(&setup.file, "exact", &["read", "land:main"], &[], "30d");
    let under = token(
        &setup.file,
        "under",
        &["read", "land:release/*"],
        &[],
        "30d",
    );
    let all = token(&setup.file, "all", &["land:*"], &[], "30d");
    std::thread::sleep(Duration::from_millis(1200));

    assert_eq!(move_ref(&exact, "main", None, root).status, 200);
    assert_eq!(move_ref(&exact, "release/1", None, root).status, 403);
    assert_eq!(
        move_ref(&exact, "mainline", None, root).status,
        403,
        "an exact name is not a prefix"
    );
    assert_eq!(move_ref(&under, "main", Some(root), root).status, 403);
    assert_eq!(move_ref(&under, "release/1", None, root).status, 200);
    assert_eq!(
        move_ref(&under, "release/1/2", None, root).status,
        200,
        "any depth"
    );
    assert_eq!(
        move_ref(&under, "release", None, root).status,
        403,
        "the prefix alone is not below it"
    );
    assert_eq!(move_ref(&under, "releases/1", None, root).status, 403);
    assert_eq!(move_ref(&all, "anything/at/all", None, root).status, 200);

    // `Land` names its ref in the body.
    let next = info(&changeset(&setup, &admin, vec![root], "next.txt")).id;
    let land = |secret: &str, name: &str| {
        post(
            &setup,
            "/v1/land",
            Some(secret),
            &LandRequest::new(next, name),
        )
    };
    assert_eq!(land(&under, "main").status, 403);
    assert_eq!(land(&exact, "main").status, 200);
}

#[test]
fn a_path_limit_allows_changes_under_its_prefixes_and_forbids_replaying_anyone_elses() {
    let (setup, admin) = start("paths");
    let root = info(&changeset(&setup, &admin, vec![], "root.txt")).id;
    let limited = token(
        &setup.file,
        "api-agent",
        &["read", "write", "land:*"],
        &["services/api", "docs/guide.md"],
        "30d",
    );
    std::thread::sleep(Duration::from_millis(1200));
    let make = |path: &str| changeset(&setup, &limited, vec![root], path);
    assert_eq!(make("services/api/x.rs").status, 200);
    assert_eq!(make("services/api").status, 200, "the prefix itself");
    assert_eq!(make("docs/guide.md").status, 200, "a file as the prefix");
    for outside in [
        "services/api-old/x.rs",
        "services/apix",
        "services/other/x.rs",
        "README.md",
    ] {
        let answer = make(outside);
        assert_eq!(
            (answer.status, answer.code()),
            (403, "PermissionDenied".to_owned()),
            "{outside}"
        );
    }
    // A chain is checked item by item.
    let ok = Change::Upsert {
        path: RepoPath::new("services/api/c.rs").unwrap(),
        kind: EntryKind::File,
        blob: upload(&setup, &limited, b"c"),
    };
    let bad = Change::Upsert {
        path: RepoPath::new("elsewhere.rs").unwrap(),
        kind: EntryKind::File,
        blob: upload(&setup, &limited, b"d"),
    };
    let chain = |second: Change| {
        use graftwood_core::{ChainItem, CreateChain};
        post(
            &setup,
            "/v1/changesets/chain",
            Some(&limited),
            &CreateChain::new(
                vec![root],
                vec![
                    ChainItem::new(vec![ok.clone()], "agent", "one"),
                    ChainItem::new(vec![second], "agent", "two"),
                ],
            ),
        )
    };
    assert_eq!(chain(bad).status, 403);
    // Replaying changes the token did not write is refused whatever its scopes.
    let created = info(&make("services/api/y.rs")).id;
    assert_eq!(
        post(
            &setup,
            "/v1/land",
            Some(&limited),
            &LandRequest::new(created, "main")
        )
        .status,
        403
    );
    assert_eq!(
        post(
            &setup,
            "/v1/rebase",
            Some(&limited),
            &serde_json::json!({"changeset": created, "onto": root})
        )
        .status,
        403
    );
    assert_eq!(
        post(
            &setup,
            "/v1/refs/main",
            Some(&limited),
            &UpdateRef::new(None, created)
        )
        .status,
        200,
        "moving a ref to a changeset that exists writes no changes"
    );
}

#[test]
fn the_principal_is_recorded_on_what_a_token_creates_and_cannot_be_set_by_the_client() {
    let (setup, admin) = start("principal");
    let bot = token(&setup.file, "ci-bot", &["read", "write"], &[], "30d");
    std::thread::sleep(Duration::from_millis(1200));
    let id = info(&changeset(&setup, &bot, vec![], "a.txt")).id;
    let record = get(&setup, &format!("/v1/changesets/{id}"), Some(&bot)).json();
    assert_eq!(record["metadata"]["principal"], "ci-bot");

    let blob = upload(&setup, &admin, b"x");
    let mut forged = CreateChangeset::new(
        vec![id],
        vec![Change::Upsert {
            path: RepoPath::new("b.txt").unwrap(),
            kind: EntryKind::File,
            blob,
        }],
        "agent",
        "forged",
    );
    forged
        .metadata
        .insert("principal".to_owned(), "admin".to_owned());
    let answer = post(&setup, "/v1/changesets", Some(&bot), &forged);
    assert_eq!(
        (answer.status, answer.code()),
        (400, "InvalidArgument".to_owned())
    );
}

#[test]
fn whoami_says_what_a_token_may_do_and_never_says_the_token() {
    let (setup, _) = start("whoami");
    let secret = token(
        &setup.file,
        "ci-bot",
        &["read", "land:release/*"],
        &["a/b"],
        "30d",
    );
    std::thread::sleep(Duration::from_millis(1200));
    let answer = get(&setup, "/v1/whoami", Some(&secret));
    assert_eq!(answer.status, 200);
    let who: WhoAmI = serde_json::from_str(&answer.text).unwrap();
    let principal = who.principal.unwrap();
    assert_eq!(
        (principal.id.as_str(), principal.kind.as_str()),
        ("ci-bot", "agent")
    );
    assert_eq!(who.scopes, ["read", "land:release/*"]);
    assert_eq!(who.paths, ["a/b"]);
    assert!(who.expires.unwrap() > 0);
    assert!(!answer.text.contains(&secret));
}

#[test]
fn a_token_is_never_in_the_file_a_listing_or_an_error() {
    let (setup, admin) = start("secrets");
    let secret = token(&setup.file, "ci-bot", &["read"], &[], "30d");
    let file = std::fs::read_to_string(&setup.file).unwrap();
    assert!(!file.contains(&secret) && !file.contains(&admin));
    assert!(file.contains("ci-bot"));
    let mut out = Vec::new();
    let list = TokenAction::List {
        file: setup.file.clone(),
    };
    run_command(&Command::Tokens { action: list }, &mut out).unwrap();
    let listing = String::from_utf8(out).unwrap();
    assert!(listing.contains("ci-bot") && !listing.contains(&secret) && !listing.contains("gw1_"));
    let refused = get(&setup, "/v1/refs", Some(&format!("{secret}x")));
    assert!(!refused.text.contains(&secret));
    assert!(secret.starts_with("gw1_") && secret.len() == 47, "{secret}");
}

#[test]
fn a_revoked_token_stops_working_and_a_corrupted_file_keeps_the_last_good_set() {
    let (setup, admin) = start("revoke");
    let victim = token(&setup.file, "victim", &["read"], &[], "30d");
    let deadline = Instant::now() + Duration::from_secs(3);
    while get(&setup, "/v1/refs", Some(&victim)).status != 200 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut out = Vec::new();
    let revoke = TokenAction::Revoke {
        file: setup.file.clone(),
        id: None,
        principal: Some("victim".to_owned()),
    };
    run_command(&Command::Tokens { action: revoke }, &mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap().trim(), "revoked 1");
    let deadline = Instant::now() + Duration::from_secs(3);
    while get(&setup, "/v1/refs", Some(&victim)).status != 401 {
        assert!(
            Instant::now() < deadline,
            "a revoked token was still accepted after three seconds"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // A bad edit neither opens the server nor locks it out.
    std::fs::write(&setup.file, "{ not json").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&setup.file, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::thread::sleep(Duration::from_millis(2200));
    assert_eq!(
        get(&setup, "/v1/refs", Some(&admin)).status,
        200,
        "the last good set still holds"
    );
    assert_eq!(get(&setup, "/v1/refs", Some(&victim)).status, 401);
    assert_eq!(get(&setup, "/v1/refs", None).status, 401);
}

#[tokio::test]
async fn a_server_does_not_start_on_a_tokens_file_it_cannot_use() {
    let dir = scratch("startup");
    let bind = |file: &Path| {
        let config = ServerConfig::new("127.0.0.1:0".parse().unwrap()).with_tokens_file(file);
        async move { Server::bind(&config).await.map(|_| ()) }
    };
    let missing = bind(&dir.join("missing.json"))
        .await
        .unwrap_err()
        .to_string();
    assert!(missing.contains("missing.json"), "{missing}");
    let garbage = dir.join("garbage.json");
    std::fs::write(&garbage, "{").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&garbage, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert!(bind(&garbage).await.is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = dir.join("open.json");
        token(&file, "x", &["read"], &[], "1d");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let readable = bind(&file).await.unwrap_err().to_string();
        assert!(readable.contains("chmod 600"), "{readable}");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        bind(&file).await.unwrap();
    }
}

#[test]
fn the_tokens_commands_refuse_what_the_spec_forbids() {
    let dir = scratch("commands");
    let file = dir.join("t.json");
    let create = |principal: &str, scope: &[&str], path: &[&str], expires: &str| {
        let action = TokenAction::Create {
            file: file.clone(),
            principal: principal.to_owned(),
            kind: TokenKind::User,
            scope: scope.iter().map(|text| (*text).to_owned()).collect(),
            path: path.iter().map(|text| (*text).to_owned()).collect(),
            expires: expires.to_owned(),
        };
        run_command(&Command::Tokens { action }, &mut Vec::new())
    };
    assert!(create("ok", &["read"], &[], "30d").is_ok());
    for (principal, scope, path, expires) in [
        ("Upper", vec!["read"], vec![], "30d"),
        ("", vec!["read"], vec![], "30d"),
        ("ok", vec!["admin"], vec![], "30d"),
        ("ok", vec!["land:a*b"], vec![], "30d"),
        ("ok", vec!["land:"], vec![], "30d"),
        ("ok", vec!["read"], vec!["../x"], "30d"),
        ("ok", vec!["read"], vec![], "366d"),
        ("ok", vec!["read"], vec![], "0s"),
        ("ok", vec!["read"], vec![], "soon"),
        ("ok", vec!["read"], vec![], "30"),
    ] {
        assert!(
            create(principal, &scope, &path, expires).is_err(),
            "{principal:?} {scope:?} {path:?} {expires}"
        );
    }
    assert!(create("ok", &["read"], &[], "365d").is_ok());
    for (id, principal) in [
        (None, None),
        (Some("x".to_owned()), Some("y".to_owned())),
        (Some("nope".to_owned()), None),
    ] {
        let action = TokenAction::Revoke {
            file: file.clone(),
            id,
            principal,
        };
        assert!(run_command(&Command::Tokens { action }, &mut Vec::new()).is_err());
    }
    let list = TokenAction::List {
        file: dir.join("absent.json"),
    };
    assert!(run_command(&Command::Tokens { action: list }, &mut Vec::new()).is_err());
}
