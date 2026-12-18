//! The integrity checker (task 8.5): a healthy repository is clean, and each
//! kind of damage is found, named, and does not stop the rest being checked.

use std::sync::Arc;

use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RefName, RepoId, RepoPath};
use graftwood_server::fsck::{FsckOptions, Problem};
use graftwood_server::{NewChangeset, Server};
use graftwood_store::{
    BlobStore, DerivedStore, FsBlobStore, GitCommitMap, GitOid, Reclaim, SqliteStore,
};

type Durable = Server<Arc<FsBlobStore>, Arc<SqliteStore>>;

struct Site {
    dir: tempfile::TempDir,
    blobs: Arc<FsBlobStore>,
    meta: Arc<SqliteStore>,
    server: Durable,
}

fn repo() -> RepoId {
    RepoId::new("fsck").unwrap()
}

fn site() -> Site {
    let dir = tempfile::tempdir().unwrap();
    let blobs = Arc::new(FsBlobStore::open(dir.path().join("blobs")).unwrap());
    let meta = Arc::new(SqliteStore::open(dir.path().join("meta.db")).unwrap());
    let server = Server::new(Arc::clone(&blobs), Arc::clone(&meta));
    Site {
        dir,
        blobs,
        meta,
        server,
    }
}

fn commit(s: &Site, parents: &[ChangesetId], files: &[(&str, &str)]) -> ChangesetId {
    let mut changes = Vec::new();
    for (p, content) in files {
        let blob = s
            .server
            .upload_blob(&repo(), content.as_bytes().to_vec())
            .unwrap();
        changes.push(Change::Upsert {
            path: RepoPath::new(p).unwrap(),
            blob,
            mode: FileMode::Regular,
        });
    }
    s.server
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: parents.to_vec(),
                changes,
                author: "fsck".into(),
                message: format!("{files:?}"),
                timestamp_secs: 1_700_000_000,
            },
        )
        .unwrap()
        .id
}

/// A (src/a, doc/readme), then b on top (src/a changed, src/b added), landed.
fn history(s: &Site) -> (ChangesetId, ChangesetId) {
    let a = commit(s, &[], &[("src/a", "alpha"), ("doc/readme", "read me")]);
    let b = commit(s, &[a], &[("src/a", "alpha 2"), ("src/b", "beta")]);
    s.server
        .land(&repo(), &b, &RefName::new("main").unwrap())
        .unwrap();
    (a, b)
}

fn deep() -> FsckOptions {
    FsckOptions {
        verify_blobs: true,
        recompute: true,
        ..FsckOptions::default()
    }
}

#[test]
fn a_healthy_repository_is_clean_by_every_check() {
    let s = site();
    history(&s);
    for opts in [FsckOptions::default(), deep()] {
        let r = s.server.check_integrity(&repo(), &opts).unwrap();
        assert!(r.is_clean(), "{:?}", r.problems);
        assert_eq!(r.changesets, 2);
        assert!(r.trees >= 3 && r.blobs == 4, "{r:?}");
    }
    let r = s.server.check_integrity(&repo(), &deep()).unwrap();
    assert_eq!(r.blobs_verified, 4);
    // An empty or unknown repository is clean too.
    let empty = s
        .server
        .check_integrity(&RepoId::new("nothing").unwrap(), &deep())
        .unwrap();
    assert!(empty.is_clean() && empty.changesets == 0);
}

#[test]
fn a_missing_blob_is_found_and_named() {
    let s = site();
    history(&s);
    let gone = BlobId::of(b"beta");
    assert!(s.blobs.delete_blob(&repo(), &gone).unwrap());
    let r = s
        .server
        .check_integrity(&repo(), &FsckOptions::default())
        .unwrap();
    assert_eq!(r.problems, vec![Problem::MissingBlob { id: gone }]);
}

#[test]
fn a_damaged_blob_is_found_only_when_content_is_checked() {
    let s = site();
    history(&s);
    let id = BlobId::of(b"alpha");
    let path = s.blobs.blob_path(&repo(), &id);
    std::fs::write(&path, b"this is not the blob").unwrap();
    // Existence checks cannot see it...
    assert!(
        s.server
            .check_integrity(&repo(), &FsckOptions::default())
            .unwrap()
            .is_clean()
    );
    // ...reading it does.
    let r = s
        .server
        .check_integrity(
            &repo(),
            &FsckOptions {
                verify_blobs: true,
                ..FsckOptions::default()
            },
        )
        .unwrap();
    assert_eq!(r.problem_count, 1, "{:?}", r.problems);
    assert!(matches!(&r.problems[0], Problem::BadBlob { id: bad, .. } if *bad == id));
}

#[test]
fn a_missing_tree_is_found() {
    let s = site();
    let (_, b) = history(&s);
    let root = s.server.tree_at(&repo(), &b).unwrap();
    Reclaim::delete_trees(&*s.meta, &repo(), &[root]).unwrap();
    let r = s
        .server
        .check_integrity(&repo(), &FsckOptions::default())
        .unwrap();
    assert!(
        r.problems
            .iter()
            .any(|p| matches!(p, Problem::BadTree { id, why } if *id == root && why == "missing")),
        "{:?}",
        r.problems
    );
}

#[test]
fn a_changeset_missing_from_the_log_is_found_by_its_child_and_its_ref() {
    let s = site();
    let (a, b) = history(&s);
    Reclaim::delete_changesets(&*s.meta, &repo(), &[a]).unwrap();
    let r = s
        .server
        .check_integrity(&repo(), &FsckOptions::default())
        .unwrap();
    assert!(
        r.problems.contains(&Problem::MissingParent {
            child: b,
            parent: a
        }),
        "{:?}",
        r.problems
    );

    let s = site();
    let (_, b) = history(&s);
    Reclaim::delete_changesets(&*s.meta, &repo(), &[b]).unwrap();
    let r = s
        .server
        .check_integrity(&repo(), &FsckOptions::default())
        .unwrap();
    assert!(
        r.problems.iter().any(
            |p| matches!(p, Problem::DanglingRef { name, target } if name == "main" && *target == b)
        ),
        "{:?}",
        r.problems
    );
}

#[test]
fn a_wrong_cached_root_is_found_only_by_recomputing() {
    let s = site();
    let (_, b) = history(&s);
    let wrong = s.server.tree_at(&repo(), &b).unwrap();
    // Point b's cached root at some other tree.
    let other = s.server.empty_tree(&repo()).unwrap();
    assert_ne!(other, wrong);
    DerivedStore::put(&*s.meta, &repo(), "root-tree", 1, &b, other.as_bytes()).unwrap();

    let plain = s
        .server
        .check_integrity(&repo(), &FsckOptions::default())
        .unwrap();
    assert!(
        plain
            .problems
            .iter()
            .all(|p| !matches!(p, Problem::WrongRootTree { .. })),
        "the cache is trusted without recompute"
    );
    let r = s.server.check_integrity(&repo(), &deep()).unwrap();
    assert!(
        r.problems.contains(&Problem::WrongRootTree {
            id: b,
            cached: other,
            actual: wrong
        }),
        "{:?}",
        r.problems
    );
}

#[test]
fn every_problem_is_counted_and_the_report_is_bounded() {
    let s = site();
    history(&s);
    for text in ["alpha", "alpha 2", "beta", "read me"] {
        s.blobs
            .delete_blob(&repo(), &BlobId::of(text.as_bytes()))
            .unwrap();
    }
    let r = s
        .server
        .check_integrity(
            &repo(),
            &FsckOptions {
                max_problems: 2,
                ..FsckOptions::default()
            },
        )
        .unwrap();
    assert_eq!(r.problem_count, 4);
    assert_eq!(r.problems.len(), 2);
    let _ = &s.dir;
}

#[test]
fn a_git_mapping_to_a_missing_changeset_is_found() {
    let s = site();
    history(&s);
    let missing = ChangesetId::from_bytes([9; 32]);
    let git = GitOid::from_bytes(&[1; 20]).unwrap();
    s.server
        .meta()
        .record_git_commit(&repo(), git, missing)
        .unwrap();
    let r = s
        .server
        .check_integrity(&repo(), &FsckOptions::default())
        .unwrap();
    assert!(
        r.problems
            .iter()
            .any(|p| matches!(p, Problem::DanglingGitMapping { git: g, changeset } if *g == git && *changeset == missing)),
        "{:?}",
        r.problems
    );
}
