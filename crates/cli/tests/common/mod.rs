//! Helpers shared by the CLI's integration tests.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use graftwood_client::{Client, Options};
use graftwood_core::{Change, ChangesetId, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::{MoveMode, NewChangeset};
use graftwood_server::InMemoryServer;
use graftwood_server::net::{AllowAll, Authenticator, Listener, NetConfig, serve};
use serde_json::Value;
use tokio::sync::oneshot;

pub const GW: &str = env!("CARGO_BIN_EXE_gw");

pub struct TestServer {
    pub addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TestServer {
    pub fn start(auth: Arc<dyn Authenticator>) -> Self {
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

pub fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

pub fn main_ref() -> RefName {
    RefName::new("main").unwrap()
}

/// Put files on the server as a new changeset and move main to it.
pub fn publish(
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

pub struct Run {
    pub code: i32,
    pub out: String,
    pub err: String,
}

impl Run {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.out))
    }
}

pub struct Env {
    pub server: TestServer,
    pub home: tempfile::TempDir,
    pub work: tempfile::TempDir,
}

impl Env {
    pub fn new() -> Self {
        Self::with(Arc::new(AllowAll))
    }

    pub fn with(auth: Arc<dyn Authenticator>) -> Self {
        Self {
            server: TestServer::start(auth),
            home: tempfile::tempdir().unwrap(),
            work: tempfile::tempdir().unwrap(),
        }
    }

    pub fn client(&self) -> Client {
        Client::connect_tcp(self.server.addr, &Options::default()).unwrap()
    }

    pub fn dir(&self, name: &str) -> PathBuf {
        self.work.path().join(name)
    }

    pub fn gw_in(&self, dir: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> Run {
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

    pub fn gw(&self, args: &[&str]) -> Run {
        self.gw_in(self.work.path(), args, &[])
    }
}

pub fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, text).unwrap();
}

pub fn types_match(spec: &str, value: &Value) -> bool {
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
pub fn conforms(value: &Value, shape: &Value, what: &str) {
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
