//! Garbage collection (task 8.4): what is collected, what never is, and that
//! history, files and every ref still work afterwards.

use std::time::Duration;

use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RefName, RepoId, RepoPath};
use graftwood_server::gc::{GcOptions, GcReport};
use graftwood_server::{NewChangeset, Server};
use graftwood_store::{
    BlobStore, ChangesetLog, FsBlobStore, GitOid, MemoryStore, MetaStore, Reclaim, SqliteStore,
    unix_now,
};

fn repo() -> RepoId {
    RepoId::new("gc").unwrap()
}

fn main_ref() -> RefName {
    RefName::new("main").unwrap()
}

fn commit<B: BlobStore, M: MetaStore>(
    server: &Server<B, M>,
    parents: &[ChangesetId],
    files: &[(&str, &str)],
    deletes: &[&str],
) -> ChangesetId {
    let mut changes = Vec::new();
    for (p, content) in files {
        let blob = server
            .upload_blob(&repo(), content.as_bytes().to_vec())
            .unwrap();
        changes.push(Change::Upsert {
            path: RepoPath::new(p).unwrap(),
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
                author: "gc".into(),
                message: format!("{files:?} {deletes:?}"),
                timestamp_secs: 1_700_000_000,
            },
        )
        .unwrap()
        .id
}

fn land<B: BlobStore, M: MetaStore>(server: &Server<B, M>, id: &ChangesetId) {
    server.land(&repo(), id, &main_ref()).unwrap();
}

fn blob_id(text: &str) -> BlobId {
    BlobId::of(text.as_bytes())
}

/// Options that treat everything written so far as old.
fn aged() -> GcOptions {
    GcOptions {
        unlanded_retention: Duration::from_secs(86_400),
        grace: Duration::from_secs(3_600),
        now: unix_now() + 30 * 86_400,
        ..GcOptions::default()
    }
}

fn exists<B: BlobStore, M: MetaStore>(server: &Server<B, M>, id: &ChangesetId) -> bool {
    ChangesetLog::contains(server.meta(), &repo(), id).unwrap()
}

fn scenario<B: BlobStore, M: MetaStore + Reclaim>(server: Server<B, M>) {
    // Landed history: a, b on main.
    let a = commit(
        &server,
        &[],
        &[("src/lib.rs", "one"), ("README", "hello")],
        &[],
    );
    let b = commit(&server, &[a], &[("src/lib.rs", "two")], &[]);
    land(&server, &b);

    // A release branch that is later deleted: its history was landed, so it stays.
    let r1 = commit(&server, &[b], &[("release/notes", "v1")], &[]);
    let rel = RefName::new("release/1").unwrap();
    server.land(&repo(), &r1, &rel).unwrap();
    let current = server.get_ref(&repo(), &rel).unwrap();
    server.delete_ref(&repo(), &rel, current.unwrap()).unwrap();

    // Never landed: x (old, with a child y) and z, plus a blob nobody used.
    let x = commit(&server, &[b], &[("scratch/x", "experiment x")], &[]);
    let y = commit(&server, &[x], &[("scratch/y", "experiment y")], &["README"]);
    let z = commit(&server, &[b], &[("scratch/z", "experiment z")], &[]);
    let unused = server.upload_blob(&repo(), b"never used".to_vec()).unwrap();

    // Map a git commit to kept and doomed changesets, so collection has
    // mappings to keep and mappings to remove.
    let git = |n: u8| GitOid::from_bytes(&[n; 20]).unwrap();
    for (n, id) in [(1, a), (2, x), (3, y), (4, z)] {
        server
            .meta()
            .record_git_commit(&repo(), git(n), id)
            .unwrap();
    }

    // Nothing is old yet by the real clock, so nothing goes.
    let fresh = server
        .collect_garbage(&repo(), &GcOptions::default())
        .unwrap();
    assert_eq!(fresh.changesets_removed, 0);
    assert_eq!(
        (fresh.trees_removed, fresh.blobs_removed),
        (0, 0),
        "{fresh:?}"
    );

    // A dry run on aged data reports, and changes nothing.
    let dry = server
        .collect_garbage(
            &repo(),
            &GcOptions {
                dry_run: true,
                ..aged()
            },
        )
        .unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.changesets_removed, 3, "{dry:?}");
    assert!(dry.blobs_removed >= 4, "{dry:?}");
    for id in [&x, &y, &z] {
        assert!(exists(&server, id));
    }
    assert!(server.has_blob(&repo(), &unused).unwrap());
    assert_eq!(
        server
            .meta()
            .changeset_for_git_commit(&repo(), &git(2))
            .unwrap(),
        Some(x),
        "a dry run keeps mappings"
    );

    // The real run removes exactly the same.
    let report = server.collect_garbage(&repo(), &aged()).unwrap();
    assert_eq!(
        GcReport {
            dry_run: false,
            ..dry.clone()
        },
        report,
        "a dry run predicts the run"
    );
    for id in [&x, &y, &z] {
        assert!(!exists(&server, id), "unlanded work is collected");
    }
    for id in [&a, &b, &r1] {
        assert!(exists(&server, id), "landed history is never collected");
    }
    for n in [2u8, 3, 4] {
        assert_eq!(
            server
                .meta()
                .changeset_for_git_commit(&repo(), &git(n))
                .unwrap(),
            None,
            "a collected changeset's mappings are removed"
        );
    }
    assert_eq!(
        server
            .meta()
            .changeset_for_git_commit(&repo(), &git(1))
            .unwrap(),
        Some(a),
        "a kept changeset's mappings stay"
    );
    for gone in ["never used", "experiment x", "experiment y", "experiment z"] {
        assert!(!server.has_blob(&repo(), &blob_id(gone)).unwrap(), "{gone}");
    }
    // Content that landed history needs is untouched, including what only an
    // older landed changeset has, and what only a deleted release has.
    for kept in ["one", "two", "hello", "v1"] {
        assert!(server.has_blob(&repo(), &blob_id(kept)).unwrap(), "{kept}");
    }

    // Everything that remains still reads.
    let tip = server.get_ref(&repo(), &main_ref()).unwrap().unwrap();
    assert_eq!(tip, b);
    let file = |rev: &ChangesetId, p: &str| {
        server
            .file_at(&repo(), rev, &RepoPath::new(p).unwrap())
            .unwrap()
    };
    assert!(file(&b, "src/lib.rs").is_some());
    assert!(file(&a, "README").is_some());
    assert!(file(&r1, "release/notes").is_some());
    assert!(file(&b, "scratch/x").is_none());

    // Collecting again finds nothing.
    let again = server.collect_garbage(&repo(), &aged()).unwrap();
    assert_eq!(
        (
            again.changesets_removed,
            again.trees_removed,
            again.blobs_removed
        ),
        (0, 0, 0),
        "{again:?}"
    );

    // And new work after a collection is unaffected.
    let c = commit(&server, &[b], &[("src/new.rs", "new")], &[]);
    land(&server, &c);
    assert!(file(&c, "src/new.rs").is_some());
}

#[test]
fn collecting_in_memory() {
    let store = std::sync::Arc::new(MemoryStore::new());
    scenario(Server::new(store.clone(), store));
}

#[test]
fn collecting_on_durable_stores() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::new(
        FsBlobStore::open(dir.path().join("blobs")).unwrap(),
        SqliteStore::open(dir.path().join("meta.db")).unwrap(),
    );
    scenario(server);
    // The collected positions are not reused, even after a restart.
    let meta = SqliteStore::open(dir.path().join("meta.db")).unwrap();
    let seqs: Vec<u64> = Reclaim::changeset_ages(&meta, &repo(), 0, 100)
        .unwrap()
        .iter()
        .map(|(e, _)| e.seq)
        .collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
    assert!(
        seqs.iter().any(|s| *s > seqs.len() as u64),
        "a gap is left: {seqs:?}"
    );
}

#[test]
fn young_unlanded_work_and_what_it_builds_on_is_kept() {
    let store = std::sync::Arc::new(MemoryStore::new());
    let server = Server::new(store.clone(), store);
    let a = commit(&server, &[], &[("f", "base")], &[]);
    land(&server, &a);
    let old_parent = commit(&server, &[a], &[("g", "parent")], &[]);
    let child = commit(&server, &[old_parent], &[("h", "child")], &[]);

    // Everything is aged 30 days, but `child` is "young" against a retention
    // that reaches back far enough to cover it, and it needs its parent.
    let opts = GcOptions {
        unlanded_retention: Duration::from_secs(60 * 86_400),
        ..aged()
    };
    let report = server.collect_garbage(&repo(), &opts).unwrap();
    assert_eq!(report.changesets_removed, 0, "{report:?}");
    assert!(exists(&server, &child) && exists(&server, &old_parent));
    assert!(server.has_blob(&repo(), &blob_id("child")).unwrap());

    // Once past retention, the pair goes together.
    let report = server.collect_garbage(&repo(), &aged()).unwrap();
    assert_eq!(report.changesets_removed, 2, "{report:?}");
    assert!(!exists(&server, &child) && !exists(&server, &old_parent));
}

#[test]
fn work_in_progress_is_protected_by_the_grace_period() {
    let store = std::sync::Arc::new(MemoryStore::new());
    let server = Server::new(store.clone(), store);
    let a = commit(&server, &[], &[("f", "base")], &[]);
    land(&server, &a);
    // A client has uploaded a blob and is about to create the changeset.
    let pending = server
        .upload_blob(&repo(), b"about to be used".to_vec())
        .unwrap();
    // The run starts now, with the real clock and the default grace.
    let report = server
        .collect_garbage(&repo(), &GcOptions::default())
        .unwrap();
    assert_eq!(report.blobs_removed, 0);
    assert!(server.has_blob(&repo(), &pending).unwrap());
    let c = commit(&server, &[a], &[("g", "about to be used")], &[]);
    land(&server, &c);

    // Uploading an old blob again renews it, so it is not swept from under
    // the changeset about to use it.
    let old = server
        .upload_blob(&repo(), b"old and unused".to_vec())
        .unwrap();
    let later = GcOptions {
        grace: Duration::from_secs(3_600),
        now: unix_now() + 2 * 3_600,
        ..GcOptions::default()
    };
    server
        .upload_blob(&repo(), b"old and unused".to_vec())
        .unwrap();
    // (Renewed "now", which is still two hours before the run's clock.) With a
    // run clock only a minute later it is protected:
    let soon = GcOptions {
        now: unix_now() + 60,
        ..later.clone()
    };
    assert_eq!(
        server
            .collect_garbage(&repo(), &soon)
            .unwrap()
            .blobs_removed,
        0
    );
    assert!(server.has_blob(&repo(), &old).unwrap());
    // Two hours on, nothing renewed it, so it goes.
    assert_eq!(
        server
            .collect_garbage(&repo(), &later)
            .unwrap()
            .blobs_removed,
        1
    );
    assert!(!server.has_blob(&repo(), &old).unwrap());
}

#[test]
fn a_ref_pointing_at_a_missing_changeset_stops_the_run_before_deleting() {
    // The run must never delete on the strength of an inconsistent view.
    let store = std::sync::Arc::new(MemoryStore::new());
    let server = Server::new(store.clone(), store.clone());
    let a = commit(&server, &[], &[("f", "base")], &[]);
    land(&server, &a);
    let unlanded = commit(&server, &[a], &[("g", "unlanded")], &[]);
    // Damage: remove the landed changeset from under its ref.
    Reclaim::delete_changesets(&*store, &repo(), &[a]).unwrap();
    let err = server.collect_garbage(&repo(), &aged()).unwrap_err();
    assert!(err.to_string().contains("not in the log"), "{err}");
    assert!(exists(&server, &unlanded), "nothing was deleted");
}
