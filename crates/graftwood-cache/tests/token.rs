//! A cache in front of a server that requires tokens sends its own read token to the server and
//! nothing else does: its clients are served without one, and a token file others can read is refused.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use graftwood_cache::{Cache, CacheConfig};
use graftwood_core::{FetchObjects, FrameWriter, ObjectKind, object_id};
use graftwood_listen::Listen;
use graftwood_server::{Command, Server, ServerConfig, TokenAction, TokenKind, run_command};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gwc-token-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn token(file: &Path, principal: &str, scopes: &[&str]) -> String {
    let action = TokenAction::Create {
        file: file.to_owned(),
        principal: principal.to_owned(),
        kind: TokenKind::Service,
        scope: scopes.iter().map(|scope| (*scope).to_owned()).collect(),
        path: Vec::new(),
        expires: "1d".to_owned(),
    };
    let mut out = Vec::new();
    run_command(&Command::Tokens { action }, &mut out).unwrap();
    String::from_utf8(out).unwrap().trim().to_owned()
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into()
}

fn serve_cache(config: CacheConfig) -> String {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let cache = Cache::bind(&config).await.unwrap();
                sender.send(cache.local_addr()).unwrap();
                cache.serve(std::future::pending()).await.unwrap();
            });
    });
    format!("http://{}", receiver.recv().unwrap())
}

#[test]
fn the_cache_reads_with_its_own_token_and_serves_its_clients_without_one() {
    let dir = scratch("reads");
    let file = dir.join("tokens.json");
    let writer = token(&file, "writer", &["write"]);
    let reader = token(&file, "cache", &["read"]);
    let (sender, receiver) = std::sync::mpsc::channel();
    let config = ServerConfig::new("127.0.0.1:0".parse().unwrap()).with_tokens_file(&file);
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let server = Server::bind(&config).await.unwrap();
            sender.send(server.local_addr()).unwrap();
            server.serve(std::future::pending()).await.unwrap();
        });
    });
    let server = format!("http://{}", receiver.recv().unwrap());
    let blob = b"served from behind a token";
    let id = object_id(ObjectKind::Blob, blob);
    let mut frames = FrameWriter::new();
    frames.push(id, blob);
    let frames = frames.finish();
    // The server reloads its file each second: wait until it knows the writer.
    for _ in 0..60 {
        let sent = agent()
            .post(&format!("{server}/v1/blobs"))
            .header("authorization", format!("Bearer {writer}"))
            .send(&frames[..]);
        if sent.unwrap().status().as_u16() == 200 {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let token_file = dir.join("cache-token");
    std::fs::write(&token_file, format!("{reader}\n")).unwrap();
    std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut with = CacheConfig::new(Listen::Tcp("127.0.0.1:0".parse().unwrap()), &server);
    with.upstream_token_file = Some(token_file.clone());
    let cache = serve_cache(with);
    let without = serve_cache(CacheConfig::new(
        Listen::Tcp("127.0.0.1:0".parse().unwrap()),
        &server,
    ));

    let fetch = serde_json::to_vec(&FetchObjects::new(vec![id])).unwrap();
    let ask = |base: &str| {
        let answer = agent()
            .post(&format!("{base}/v1/objects"))
            .header("content-type", "application/json")
            .send(&fetch[..])
            .unwrap();
        let status = answer.status().as_u16();
        let mut answer = answer;
        (status, answer.body_mut().read_to_vec().unwrap())
    };
    // The cache's client sends no token at all.
    let (status, body) = ask(&cache);
    assert_eq!(status, 200);
    assert!(body.windows(blob.len()).any(|window| window == blob));
    // A cache without a token cannot read, and says so rather than serving nothing quietly.
    assert_ne!(ask(&without).0, 200);

    // A token file other users can read is refused at startup.
    std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o644)).unwrap();
    let mut open = CacheConfig::new(Listen::Tcp("127.0.0.1:0".parse().unwrap()), &server);
    open.upstream_token_file = Some(token_file.clone());
    let error = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(Cache::bind(&open))
        .unwrap_err()
        .to_string();
    assert!(error.contains("chmod 600"), "{error}");
    std::fs::write(&token_file, "").unwrap();
    std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let empty = tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(Cache::bind(&open))
        .unwrap_err()
        .to_string();
    assert!(empty.contains("holds no token"), "{empty}");
    open.upstream_token_file = Some(dir.join("missing"));
    assert!(
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(Cache::bind(&open))
            .is_err()
    );
}
