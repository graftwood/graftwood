//! The Phase 3 exit test: a scripted session that creates changesets, lands
//! them on `main`, and reads trees and blobs back through `ObjectService`.
//!
//! It uses only the server's public API, the way a transport would, and runs
//! the same script against in-memory stores and against durable ones (a
//! filesystem blob store and a SQLite metadata store). The durable run then
//! restarts the server on the same files and checks that everything is still
//! there and still reads back the same.

use std::collections::BTreeMap;
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use graftwood_core::{
    Blob, Change, ChangesetId, FileMode, RefName, RepoId, RepoPath, TreeEntry, TreeId,
};
use graftwood_proto::ObjectService;
use graftwood_server::{
    HistoryMode, LandOutcome, MergeOutcome, MergeRequest, NewChangeset, RevertOutcome,
    RevertRequest, Server,
};
use graftwood_store::{BlobStore, FsBlobStore, MetaStore, SqliteStore};

fn repo() -> RepoId {
    RepoId::new("phase3").unwrap()
}

fn main_ref() -> RefName {
    RefName::new("main").unwrap()
}

/// Upload each file's content and create a changeset naming the blobs, the way
/// a client does. Deletions are paths to remove.
fn commit<B: BlobStore, M: MetaStore>(
    server: &Server<B, M>,
    parents: &[ChangesetId],
    files: &[(&str, &str)],
    deletes: &[&str],
    message: &str,
) -> ChangesetId {
    let mut changes = Vec::new();
    for (path, content) in files {
        let blob = server
            .upload_blob(&repo(), content.as_bytes().to_vec())
            .unwrap();
        changes.push(Change::Upsert {
            path: RepoPath::new(path).unwrap(),
            blob,
            mode: FileMode::Regular,
        });
    }
    changes.extend(deletes.iter().map(|p| Change::Delete {
        path: RepoPath::new(p).unwrap(),
    }));
    server
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: parents.to_vec(),
                changes,
                author: "Ada <ada@example.com>".into(),
                message: message.into(),
                timestamp_secs: 1_700_000_000,
            },
        )
        .unwrap()
        .id
}

fn land<B: BlobStore, M: MetaStore>(server: &Server<B, M>, id: &ChangesetId) -> LandOutcome {
    server.land(&repo(), id, &main_ref()).unwrap()
}

fn head<B: BlobStore, M: MetaStore>(server: &Server<B, M>) -> ChangesetId {
    server
        .get_ref(&repo(), &main_ref())
        .unwrap()
        .expect("main exists")
}

/// A checkout of one changeset read through `ObjectService` alone.
fn checkout<S: ObjectService>(service: &S, id: &ChangesetId) -> BTreeMap<String, String>
where
    S::Error: std::fmt::Debug,
{
    fn walk<S: ObjectService>(
        service: &S,
        tree: &TreeId,
        prefix: &str,
        out: &mut BTreeMap<String, String>,
    ) where
        S::Error: std::fmt::Debug,
    {
        let tree = service
            .get_tree(&repo(), tree)
            .unwrap()
            .expect("tree exists");
        for (name, entry) in tree.iter() {
            match entry {
                TreeEntry::File { blob, .. } => {
                    let blob: Blob = service
                        .get_blob(&repo(), blob)
                        .unwrap()
                        .expect("blob exists");
                    out.insert(
                        format!("{prefix}{name}"),
                        String::from_utf8(blob.into_content()).unwrap(),
                    );
                }
                TreeEntry::Dir(sub) => walk(service, sub, &format!("{prefix}{name}/"), out),
            }
        }
    }
    let root = service
        .get_root_tree(&repo(), id)
        .unwrap()
        .expect("changeset exists");
    let mut files = BTreeMap::new();
    walk(service, &root, "", &mut files);
    files
}

/// What the script leaves on `main`, in order from oldest to newest.
struct Outcome {
    /// `main`'s changesets, oldest first.
    line: Vec<ChangesetId>,
    /// The files on `main` at the end.
    final_files: BTreeMap<String, String>,
}

fn script<B: BlobStore + 'static, M: MetaStore + 'static>(server: Arc<Server<B, M>>) -> Outcome {
    let s = &*server;

    // 1. The first changeset creates `main`.
    let c1 = commit(
        s,
        &[],
        &[
            ("README.md", "# graftwood"),
            ("src/lib.rs", "pub fn one() {}"),
            ("src/util/mod.rs", "// util"),
        ],
        &[],
        "initial commit",
    );
    assert!(matches!(
        land(s, &c1),
        LandOutcome::Landed { rebased: 0, .. }
    ));
    assert_eq!(head(s), c1);

    // 2. A change based on the current head is a plain fast-forward.
    let c2 = commit(
        s,
        &[c1],
        &[("src/lib.rs", "pub fn one() {}\npub fn two() {}")],
        &[],
        "add two",
    );
    assert!(matches!(
        land(s, &c2),
        LandOutcome::Landed {
            rebased: 0,
            attempts: 1,
            ..
        }
    ));

    // 3. Two agents start from c2. One lands, and the other, now stale, is
    //    rebased by the server onto the new head and lands too.
    let agent_a = commit(s, &[c2], &[("docs/a.md", "from agent a")], &[], "agent a");
    let agent_b = commit(
        s,
        &[c2],
        &[("docs/b.md", "from agent b")],
        &["src/util/mod.rs"],
        "agent b",
    );
    assert!(matches!(
        land(s, &agent_a),
        LandOutcome::Landed { rebased: 0, .. }
    ));
    let LandOutcome::Landed {
        tip: b_landed,
        rebased,
        ..
    } = land(s, &agent_b)
    else {
        panic!("agent b should land after a rebase");
    };
    assert_eq!(rebased, 1);
    assert_ne!(
        b_landed, agent_b,
        "the landed changeset is the rebased copy"
    );
    assert_eq!(head(s), b_landed);

    // 4. An agent whose work genuinely conflicts is refused, and main stays put.
    let conflicting = commit(
        s,
        &[c2],
        &[("src/lib.rs", "pub fn rewritten() {}")],
        &[],
        "conflicts with agent b? no, with c2's lib",
    );
    // `conflicting` edits lib.rs, which nobody has touched since c2, so it lands.
    assert!(matches!(land(s, &conflicting), LandOutcome::Landed { .. }));
    let again = commit(
        s,
        &[c2],
        &[("src/lib.rs", "pub fn different() {}")],
        &[],
        "another edit of lib.rs",
    );
    let before = head(s);
    let LandOutcome::Conflicts { conflicts, .. } = land(s, &again) else {
        panic!("a second edit of the same file must conflict");
    };
    assert_eq!(conflicts[0].path.as_str(), "src/lib.rs");
    assert_eq!(head(s), before, "a conflicting landing moves nothing");

    // 5. Landing work that is already on main is recognized, not repeated.
    assert!(matches!(
        land(s, &agent_b),
        LandOutcome::AlreadyLanded { .. }
    ));

    // 6. A bad change lands, and is then undone by a revert that also lands.
    let bad = commit(
        s,
        &[head(s)],
        &[("README.md", "vandalized")],
        &[],
        "bad change",
    );
    assert!(matches!(land(s, &bad), LandOutcome::Landed { .. }));
    let landed_bad = head(s);
    let RevertOutcome::Reverted(undo) = s
        .revert(
            &repo(),
            RevertRequest {
                target: landed_bad,
                onto: landed_bad,
                author: "Ada <ada@example.com>".into(),
                message: "revert the bad change".into(),
                timestamp_secs: 1_700_000_100,
            },
        )
        .unwrap()
    else {
        panic!("the revert should apply cleanly");
    };
    assert!(matches!(land(s, &undo.id), LandOutcome::Landed { .. }));
    assert_eq!(checkout(s, &head(s))["README.md"], "# graftwood");

    // 7. Two lines of work are merged into one changeset with two parents.
    let line_a = commit(s, &[head(s)], &[("feature/a.rs", "a")], &[], "feature a");
    let line_b = commit(s, &[head(s)], &[("feature/b.rs", "b")], &[], "feature b");
    let MergeOutcome::Merged(merged) = s
        .merge(
            &repo(),
            MergeRequest {
                ours: line_a,
                theirs: line_b,
                author: "Ada <ada@example.com>".into(),
                message: "merge feature b into a".into(),
                timestamp_secs: 1_700_000_200,
            },
        )
        .unwrap()
    else {
        panic!("disjoint features merge cleanly");
    };
    assert!(matches!(land(s, &merged.id), LandOutcome::Landed { .. }));

    // 8. Many agents land independent work at once.
    let base = head(s);
    let barrier = Arc::new(Barrier::new(10));
    let agents: Vec<_> = (0..10)
        .map(|i| {
            let (server, barrier) = (Arc::clone(&server), Arc::clone(&barrier));
            thread::spawn(move || {
                let work = commit(
                    &server,
                    &[base],
                    &[(&format!("agents/{i}.txt"), &format!("work {i}"))],
                    &[],
                    &format!("agent {i}"),
                );
                barrier.wait();
                assert!(matches!(
                    server.land(&repo(), &work, &main_ref()).unwrap(),
                    LandOutcome::Landed { .. }
                ));
            })
        })
        .collect();
    for agent in agents {
        agent.join().unwrap();
    }

    // Everything above is visible on main, read back through ObjectService.
    let end = head(s);
    let final_files = checkout(s, &end);
    for i in 0..10 {
        assert_eq!(final_files[&format!("agents/{i}.txt")], format!("work {i}"));
    }
    assert_eq!(final_files["docs/a.md"], "from agent a");
    assert_eq!(final_files["docs/b.md"], "from agent b");
    assert_eq!(final_files["feature/a.rs"], "a");
    assert_eq!(final_files["feature/b.rs"], "b");
    assert_eq!(final_files["README.md"], "# graftwood");
    assert!(
        !final_files.contains_key("src/util/mod.rs"),
        "agent b deleted it"
    );

    // `main` moved only by fast-forwards, and the subscription saw every move.
    let updates = s.ref_updates(&repo(), 0, 1000).unwrap();
    for pair in updates.windows(2) {
        assert_eq!(
            pair[1].old, pair[0].new,
            "the ref's history is a single chain"
        );
        assert!(
            s.is_ancestor(&repo(), &pair[0].new.unwrap(), &pair[1].new.unwrap())
                .unwrap()
        );
    }
    assert_eq!(updates.last().unwrap().new, Some(end));
    let waited = s
        .wait_for_ref_updates(&repo(), updates.len() as u64, 10, Duration::from_millis(50))
        .unwrap();
    assert!(waited.is_empty(), "nothing newer than the last update");

    // History of main, first parent only, from newest to oldest.
    let line: Vec<ChangesetId> = s
        .full_history(&repo(), &end, HistoryMode::FirstParent)
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .rev()
        .collect();
    assert_eq!(line[0], c1);
    assert_eq!(*line.last().unwrap(), end);
    for id in &line {
        assert!(s.is_landed(&repo(), id).unwrap());
    }
    assert!(
        !s.is_landed(&repo(), &agent_b).unwrap(),
        "superseded by its rebased copy"
    );

    // Every changeset on main reads back through ObjectService, verified.
    for id in &line {
        let changeset = s.get_changeset(&repo(), id).unwrap().unwrap();
        assert_eq!(changeset.id(), *id);
    }

    Outcome { line, final_files }
}

#[test]
fn the_scripted_session_works_in_memory() {
    let server = Arc::new(Server::in_memory());
    let outcome = script(server);
    assert!(outcome.line.len() > 10);
}

#[test]
fn the_scripted_session_works_on_durable_stores_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let open = || {
        Server::new(
            FsBlobStore::open(dir.path().join("blobs")).unwrap(),
            SqliteStore::open(dir.path().join("meta.db")).unwrap(),
        )
    };

    let outcome = script(Arc::new(open()));

    // A fresh server on the same files: nothing is held in memory.
    let restarted = open();
    let end = head(&restarted);
    assert_eq!(end, *outcome.line.last().unwrap());
    assert_eq!(checkout(&restarted, &end), outcome.final_files);
    let line: Vec<ChangesetId> = restarted
        .full_history(&repo(), &end, HistoryMode::FirstParent)
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .rev()
        .collect();
    assert_eq!(line, outcome.line);

    // And it keeps working: more work lands on top.
    let more = commit(
        &restarted,
        &[end],
        &[("after-restart.txt", "still here")],
        &[],
        "after restart",
    );
    assert!(matches!(
        land(&restarted, &more),
        LandOutcome::Landed { .. }
    ));
    assert_eq!(
        checkout(&restarted, &head(&restarted))["after-restart.txt"],
        "still here"
    );
}
