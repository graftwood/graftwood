//! A throwaway world for one scenario: a server, a place to work, and a `gw`
//! that records what is run.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Arc;

use graftwood_client::{Client, Options};
use graftwood_core::{Change, ChangesetId, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::{MoveMode, NewChangeset};
use graftwood_server::InMemoryServer;
use graftwood_server::net::{AllowAll, Listener, NetConfig, serve};
use tokio::sync::oneshot;

pub const REPO: &str = "project";

pub struct Sandbox {
    pub root: tempfile::TempDir,
    /// The working copy the agent starts in.
    pub work: PathBuf,
    pub home: PathBuf,
    /// A directory holding the recording `gw`, first on the agent's PATH.
    pub bin: PathBuf,
    pub log: PathBuf,
    pub state: PathBuf,
    pub gw_real: PathBuf,
    pub addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

pub fn repo() -> RepoId {
    RepoId::new(REPO).expect("a valid name")
}

fn main_ref() -> RefName {
    RefName::new("main").expect("a valid name")
}

/// Find the real `gw` and the shim: next to the running executable, or named
/// by `GW_BIN`.
pub fn locate(name: &str, env_var: &str) -> PathBuf {
    if let Ok(p) = std::env::var(env_var) {
        return PathBuf::from(p);
    }
    let exe = std::env::current_exe().expect("the running executable has a path");
    let mut dir = exe.parent().expect("it has a directory").to_owned();
    if dir.ends_with("deps") {
        dir.pop();
    }
    dir.join(name)
}

impl Sandbox {
    pub fn new(gw_real: &Path, shim: &Path) -> Self {
        let root = tempfile::tempdir().expect("a temporary directory");
        let (work, home, bin, state) = (
            root.path().join("work"),
            root.path().join("home"),
            root.path().join("bin"),
            root.path().join("state"),
        );
        for d in [&home, &bin, &state] {
            std::fs::create_dir_all(d).expect("a sandbox directory");
        }
        std::os::unix::fs::symlink(shim, bin.join("gw")).expect("the shim can be linked");

        let (tx, rx) = oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .expect("a runtime")
                .block_on(async move {
                    let tcp = Listener::tcp("127.0.0.1:0").await.expect("a listener");
                    ready
                        .send(tcp.local_addr().expect("an address"))
                        .expect("the sandbox is waiting");
                    serve(
                        vec![tcp],
                        Arc::new(InMemoryServer::in_memory()),
                        NetConfig::default(),
                        Arc::new(AllowAll),
                        async {
                            let _ = rx.await;
                        },
                    )
                    .await;
                });
        });
        let addr = ready_rx.recv().expect("the server started");
        Self {
            log: root.path().join("calls.jsonl"),
            gw_real: gw_real.to_owned(),
            root,
            work,
            home,
            bin,
            state,
            addr,
            stop: Some(tx),
            thread: Some(thread),
        }
    }

    /// The environment an agent runs in.
    pub fn env(&self, outage: u32) -> Vec<(String, String)> {
        let path = format!("{}:/usr/local/bin:/usr/bin:/bin", self.bin.display());
        vec![
            ("PATH".into(), path),
            ("HOME".into(), self.home.display().to_string()),
            ("GW_SERVER".into(), self.addr.to_string()),
            ("GW_REPO".into(), REPO.into()),
            ("GW_AUTHOR".into(), "Agent <agent@example.com>".into()),
            ("GW_REAL".into(), self.gw_real.display().to_string()),
            ("GW_LOG".into(), self.log.display().to_string()),
            ("GW_STATE".into(), self.state.display().to_string()),
            ("GW_OUTAGE".into(), outage.to_string()),
        ]
    }

    /// Run the real `gw` (not recorded) in `dir`, for setting things up.
    pub fn gw(&self, dir: &Path, args: &[&str]) -> Output {
        let mut cmd = Command::new(&self.gw_real);
        cmd.env_clear().current_dir(dir).args(args);
        for (k, v) in self.env(0) {
            cmd.env(k, v);
        }
        cmd.output().expect("gw can be run")
    }

    pub fn client(&self) -> Client {
        Client::connect_tcp(self.addr, &Options::default()).expect("the server accepts connections")
    }

    /// Put a changeset on the server and move `main` to it. Returns its ID.
    pub fn land(&self, files: &[(&str, &str)], deletes: &[&str], message: &str) -> ChangesetId {
        let mut client = self.client();
        let parent = client
            .get_ref(&repo(), &main_ref())
            .expect("the server answers");
        let mut changes = Vec::new();
        for (path, content) in files {
            let blob = client
                .upload_blob(&repo(), content.as_bytes())
                .expect("an upload");
            changes.push(Change::Upsert {
                path: RepoPath::new(path).expect("a path"),
                blob,
                mode: FileMode::Regular,
            });
        }
        changes.extend(deletes.iter().map(|p| Change::Delete {
            path: RepoPath::new(p).expect("a path"),
        }));
        let id = client
            .create_changeset(
                &repo(),
                NewChangeset {
                    parents: parent.into_iter().collect(),
                    changes,
                    author: "Colleague <colleague@example.com>".into(),
                    message: message.into(),
                    timestamp_secs: 1_700_000_000,
                },
            )
            .expect("a changeset")
            .id;
        client
            .move_ref(&repo(), &main_ref(), parent, id, MoveMode::FastForwardOnly)
            .expect("main moves");
        id
    }

    /// The file at `path` on `main`.
    pub fn main_file(&self, path: &str) -> Option<String> {
        let mut client = self.client();
        let id = client.get_ref(&repo(), &main_ref()).ok()??;
        let cache_dir = tempfile::tempdir().expect("a temporary directory");
        let cache =
            graftwood_client::cache::DiskCache::open(cache_dir.path(), 1 << 22).expect("a cache");
        let mut remote = graftwood_client::fetch::Remote::new(&mut client, &cache, repo());
        let files = remote
            .fetch_changeset(&id, &graftwood_client::fetch::All)
            .ok()?;
        let (_, entry) = files.iter().find(|(p, _)| p.as_str() == path)?;
        let blob = remote.blob(&entry.blob).ok()?;
        Some(String::from_utf8_lossy(blob.content()).into_owned())
    }

    /// The messages of the changesets on `main`, newest first.
    pub fn main_history(&self) -> Vec<String> {
        let mut client = self.client();
        let Ok(Some(id)) = client.get_ref(&repo(), &main_ref()) else {
            return Vec::new();
        };
        let page = client
            .history(
                &repo(),
                &id,
                graftwood_proto::HistoryMode::FirstParent,
                None,
                1000,
            )
            .expect("history");
        page.entries
            .iter()
            .map(|e| e.changeset.message().to_owned())
            .collect()
    }

    /// How many times gw was run, as recorded, and how many of those were
    /// pretend outages.
    pub fn calls(&self) -> Vec<serde_json::Value> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = self.stop.take().map(|s| s.send(()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
