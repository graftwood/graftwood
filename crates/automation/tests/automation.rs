//! The two example automations, as real programs against a real server.

use std::net::SocketAddr;
use std::process::Command;
use std::sync::Arc;

use graftwood_client::{Client, Options};
use graftwood_core::{Change, ChangesetId, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::{MoveMode, NewChangeset};
use graftwood_server::InMemoryServer;
use graftwood_server::net::{AllowAll, Listener, NetConfig, serve};
use tokio::sync::oneshot;

const BISECT: &str = env!("CARGO_BIN_EXE_graftwood-bisect");
const AUTOREVERT: &str = env!("CARGO_BIN_EXE_graftwood-autorevert");

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

fn main_ref() -> RefName {
    RefName::new("main").unwrap()
}

struct Site {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Site {
    fn start() -> Self {
        let (tx, rx) = oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let l = Listener::tcp("127.0.0.1:0").await.unwrap();
                    ready.send(l.local_addr().unwrap()).unwrap();
                    serve(
                        vec![l],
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
        Self {
            addr: ready_rx.recv().unwrap(),
            stop: Some(tx),
            thread: Some(thread),
        }
    }

    fn client(&self) -> Client {
        Client::connect_tcp(self.addr, &Options::default()).unwrap()
    }

    fn run(&self, bin: &str, args: &[&str]) -> (i32, String, String) {
        let out = Command::new(bin)
            .env_clear()
            .env("GW_SERVER", self.addr.to_string())
            .env("GW_REPO", "project")
            .env("GW_AUTHOR", "Bot <bot@example.com>")
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        let _ = self.stop.take().map(|s| s.send(()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A changeset that sets `files`, as a child of `parent`, with `main` moved to it.
fn land(
    c: &mut Client,
    parent: Option<ChangesetId>,
    files: &[(&str, &str)],
    msg: &str,
) -> ChangesetId {
    let mut changes = Vec::new();
    for (p, content) in files {
        changes.push(Change::Upsert {
            path: RepoPath::new(p).unwrap(),
            blob: c.upload_blob(&repo(), content.as_bytes()).unwrap(),
            mode: FileMode::Regular,
        });
    }
    let id = c
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: parent.into_iter().collect(),
                changes,
                author: "Dev <dev@example.com>".into(),
                message: msg.into(),
                timestamp_secs: 1_700_000_000,
            },
        )
        .unwrap()
        .id;
    let current = c.get_ref(&repo(), &main_ref()).unwrap();
    c.move_ref(&repo(), &main_ref(), current, id, MoveMode::FastForwardOnly)
        .unwrap();
    id
}

fn read_main_file(c: &mut Client, path: &str) -> String {
    let head = c.get_ref(&repo(), &main_ref()).unwrap().unwrap();
    let mut tree = c.get_root_tree(&repo(), &head).unwrap().unwrap();
    let mut parts = path.split('/').peekable();
    loop {
        let part = parts.next().unwrap();
        let t = c.get_tree(&repo(), &tree).unwrap().unwrap();
        match t.get(part).unwrap() {
            graftwood_core::TreeEntry::Dir(d) if parts.peek().is_some() => tree = *d,
            graftwood_core::TreeEntry::File { blob, .. } => {
                let b = c.get_blob(&repo(), blob).unwrap().unwrap();
                return String::from_utf8(b).unwrap();
            }
            other => panic!("{other:?}"),
        }
    }
}

fn json(text: &str) -> serde_json::Value {
    serde_json::from_str(text).unwrap_or_else(|e| panic!("not JSON ({e}): {text}"))
}

/// A history of `n` changesets on main, each its own, returning them oldest first.
fn history(c: &mut Client, n: usize) -> Vec<ChangesetId> {
    let mut ids: Vec<ChangesetId> = Vec::new();
    for i in 0..n {
        let file = format!("f{i}.txt");
        let id = land(
            c,
            ids.last().copied(),
            &[(file.as_str(), "x")],
            &format!("change {i}"),
        );
        ids.push(id);
    }
    ids
}

#[test]
fn bisect_finds_the_first_bad_change_in_a_logarithmic_number_of_runs_with_no_checkout() {
    let site = Site::start();
    let mut c = site.client();
    let ids = history(&mut c, 40);
    let dir = tempfile::tempdir().unwrap();
    // Everything from change 23 on is bad.
    let bad = dir.path().join("bad.txt");
    std::fs::write(
        &bad,
        ids[23..]
            .iter()
            .map(|i| i.to_hex() + "\n")
            .collect::<String>(),
    )
    .unwrap();
    let runs = dir.path().join("runs.txt");
    let script = "echo \"$GW_REV\" >> \"$1\"; ! grep -q \"$GW_REV\" \"$2\"";
    let (code, out, err) = site.run(
        BISECT,
        &[
            "--good",
            &ids[0].to_hex(),
            "--bad",
            "main",
            "--",
            "sh",
            "-c",
            script,
            "sh",
            runs.to_str().unwrap(),
            bad.to_str().unwrap(),
        ],
    );
    assert_eq!(code, 0, "{out}{err}");
    let v = json(&out);
    assert_eq!(v["result"], "first_bad");
    assert_eq!(v["changeset"], ids[23].to_hex());
    assert_eq!(v["message"], "change 23");
    assert_eq!(v["author"], "Dev <dev@example.com>");
    let tested = std::fs::read_to_string(&runs).unwrap().lines().count();
    assert_eq!(v["tests"].as_u64().unwrap() as usize, tested);
    assert!(tested <= 10, "39 changesets took {tested} runs");
}

#[test]
fn bisect_works_around_what_cannot_be_tested_and_reports_what_it_cannot_decide() {
    let site = Site::start();
    let mut c = site.client();
    let ids = history(&mut c, 12);
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("bad.txt");
    std::fs::write(
        &bad,
        ids[7..]
            .iter()
            .map(|i| i.to_hex() + "\n")
            .collect::<String>(),
    )
    .unwrap();
    // Change 4 does not build: exit 125.
    let skip = dir.path().join("skip.txt");
    std::fs::write(&skip, ids[4].to_hex()).unwrap();
    let script = "grep -q \"$GW_REV\" \"$2\" && exit 125; ! grep -q \"$GW_REV\" \"$1\"";
    let args = |good: &ChangesetId| -> Vec<String> {
        [
            "--good",
            &good.to_hex(),
            "--bad",
            "main",
            "--",
            "sh",
            "-c",
            script,
            "sh",
            bad.to_str().unwrap(),
            skip.to_str().unwrap(),
        ]
        .map(String::from)
        .to_vec()
    };
    let a = args(&ids[0]);
    let (code, out, err) = site.run(BISECT, &a.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(json(&out)["changeset"], ids[7].to_hex());

    // Now the answer is the untestable one's neighbour: it cannot tell.
    std::fs::write(
        &bad,
        ids[5..]
            .iter()
            .map(|i| i.to_hex() + "\n")
            .collect::<String>(),
    )
    .unwrap();
    std::fs::write(&skip, ids[5].to_hex()).unwrap();
    let a = args(&ids[0]);
    let (code, out, _) = site.run(BISECT, &a.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(code, 1);
    let v = json(&out);
    assert_eq!(v["result"], "ambiguous");
    let names: Vec<String> = v["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, vec![ids[5].to_hex(), ids[6].to_hex()]);
}

#[test]
fn bisect_refuses_a_range_that_does_not_go_from_good_to_bad_and_bad_usage() {
    let site = Site::start();
    let mut c = site.client();
    let ids = history(&mut c, 6);
    // Good is not an ancestor of bad.
    let (code, _, err) = site.run(
        BISECT,
        &[
            "--good",
            &ids[5].to_hex(),
            "--bad",
            &ids[2].to_hex(),
            "--",
            "true",
        ],
    );
    assert_eq!(code, 1);
    assert!(err.contains("not part of"), "{err}");
    // A test that says everything is good contradicts the claim that main is bad.
    let (code, _, err) = site.run(
        BISECT,
        &[
            "--good",
            &ids[0].to_hex(),
            "--bad",
            &ids[5].to_hex(),
            "--",
            "true",
        ],
    );
    assert_eq!(code, 1);
    assert!(err.contains("tested Good"), "{err}");
    // A test that crashes stops it.
    let (code, _, err) = site.run(
        BISECT,
        &[
            "--good",
            &ids[0].to_hex(),
            "--bad",
            &ids[5].to_hex(),
            "--no-verify",
            "--",
            "sh",
            "-c",
            "kill -9 $$",
        ],
    );
    assert_eq!(code, 1);
    assert!(err.contains("stops the search"), "{err}");
    let (code, _, err) = site.run(BISECT, &["--good", "main"]);
    assert_eq!(code, 2, "{err}");
    let (code, _, _) = site.run(BISECT, &["--good", "nope", "--bad", "main", "--", "true"]);
    assert_eq!(code, 2);
}

#[test]
fn autorevert_undoes_a_change_on_the_server_and_lands_it() {
    let site = Site::start();
    let mut c = site.client();
    let c1 = land(
        &mut c,
        None,
        &[("a.txt", "a1\n"), ("b.txt", "b1\n")],
        "base",
    );
    let c2 = land(&mut c, Some(c1), &[("a.txt", "a2 broken\n")], "break a");
    let c3 = land(&mut c, Some(c2), &[("b.txt", "b3\n")], "change b");

    // A dry run makes the revert and leaves main alone.
    let (code, out, err) = site.run(AUTOREVERT, &["--target", &c2.to_hex(), "--dry-run"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(json(&out)["result"], "dry_run");
    assert_eq!(c.get_ref(&repo(), &main_ref()).unwrap(), Some(c3));

    let (code, out, err) = site.run(AUTOREVERT, &["--target", &c2.to_hex()]);
    assert_eq!(code, 0, "{out}{err}");
    let v = json(&out);
    assert_eq!(v["result"], "reverted");
    let head = c.get_ref(&repo(), &main_ref()).unwrap().unwrap();
    assert_eq!(v["landed"], head.to_hex());
    assert_eq!(
        read_main_file(&mut c, "a.txt"),
        "a1\n",
        "the bad change is undone"
    );
    assert_eq!(
        read_main_file(&mut c, "b.txt"),
        "b3\n",
        "and what came after is kept"
    );
    let cs = c.get_changeset(&repo(), &head).unwrap().unwrap();
    assert!(cs.message().starts_with("Revert \"break a\"") && cs.message().contains(&c2.to_hex()));
    assert_eq!(cs.author(), "Bot <bot@example.com>");

    // Reverting it again finds nothing to do.
    let (code, out, _) = site.run(AUTOREVERT, &["--target", &c2.to_hex()]);
    assert_eq!(
        (code, json(&out)["result"].as_str().map(str::to_owned)),
        (1, Some("nothing_to_revert".into()))
    );
}

#[test]
fn autorevert_refuses_conflicts_and_changes_that_are_not_on_the_branch() {
    let site = Site::start();
    let mut c = site.client();
    let c1 = land(&mut c, None, &[("a.txt", "a1\n")], "base");
    let c2 = land(&mut c, Some(c1), &[("a.txt", "a2\n")], "change a");
    let c3 = land(&mut c, Some(c2), &[("a.txt", "a3\n")], "change a again");

    // Something later changed the same file, so the revert would clobber it.
    let (code, out, _) = site.run(AUTOREVERT, &["--target", &c2.to_hex()]);
    assert_eq!(code, 1);
    let v = json(&out);
    assert_eq!(v["result"], "conflicts");
    assert_eq!(v["paths"], serde_json::json!(["a.txt"]));
    assert_eq!(
        c.get_ref(&repo(), &main_ref()).unwrap(),
        Some(c3),
        "main did not move"
    );

    // A changeset that was never landed is not on main, and cannot be reverted there.
    let z = c.upload_blob(&repo(), b"z").unwrap();
    let stray = c
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: vec![c1],
                changes: vec![Change::Upsert {
                    path: RepoPath::new("z.txt").unwrap(),
                    blob: z,
                    mode: FileMode::Regular,
                }],
                author: "x".into(),
                message: "stray".into(),
                timestamp_secs: 1,
            },
        )
        .unwrap()
        .id;
    let (code, out, _) = site.run(AUTOREVERT, &["--target", &stray.to_hex()]);
    assert_eq!(
        (code, json(&out)["result"].as_str().map(str::to_owned)),
        (1, Some("not_on_branch".into()))
    );
    let (code, _, err) = site.run(AUTOREVERT, &[]);
    assert_eq!(code, 2, "{err}");
    let (code, _, _) = site.run(AUTOREVERT, &["--target", "nope"]);
    assert_eq!(code, 2);
}
