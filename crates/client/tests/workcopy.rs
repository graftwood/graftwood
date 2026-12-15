//! Working copies against a real server: checkout, edit, commit.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use common::TestServer;
use graftwood_client::cache::DiskCache;
use graftwood_client::fetch::Remote;
use graftwood_client::workcopy::{CommitSpec, WorkChange, WorkError, WorkingCopy, checkout};
use graftwood_client::{Client, Options};
use graftwood_core::{Change, ChangesetId, FileMode, RepoId, RepoPath};
use graftwood_proto::NewChangeset;
use graftwood_server::net::AllowAll;

fn repo() -> RepoId {
    RepoId::new("work").unwrap()
}

struct Env {
    _server: TestServer,
    client: Client,
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    cache: DiskCache,
}

impl Env {
    fn new() -> Self {
        let server = TestServer::start(Arc::new(AllowAll));
        let client = server.tcp(&Options::default()).unwrap();
        let dir = tempfile::tempdir().unwrap();
        Self {
            root: dir.path().join("wc"),
            cache: DiskCache::open(dir.path().join("cache"), 1 << 24).unwrap(),
            _dir: dir,
            _server: server,
            client,
        }
    }

    /// Put a version of the repository on the server.
    fn seed(
        &mut self,
        parent: Option<ChangesetId>,
        files: &[(&str, &str, FileMode)],
        deletes: &[&str],
    ) -> ChangesetId {
        let mut changes = Vec::new();
        for (path, content, mode) in files {
            let blob = self
                .client
                .upload_blob(&repo(), content.as_bytes())
                .unwrap();
            changes.push(Change::Upsert {
                path: RepoPath::new(path).unwrap(),
                blob,
                mode: *mode,
            });
        }
        changes.extend(deletes.iter().map(|p| Change::Delete {
            path: RepoPath::new(p).unwrap(),
        }));
        self.client
            .create_changeset(
                &repo(),
                NewChangeset {
                    parents: parent.into_iter().collect(),
                    changes,
                    author: "seed".into(),
                    message: "seed".into(),
                    timestamp_secs: 1,
                },
            )
            .unwrap()
            .id
    }

    fn checkout(&mut self, at: &ChangesetId, sparse: &[&str]) -> WorkingCopy {
        let dirs: Vec<String> = sparse.iter().map(|s| (*s).to_owned()).collect();
        let mut remote = Remote::new(&mut self.client, &self.cache, repo());
        checkout(&self.root, &repo(), None, &mut remote, at, &dirs).unwrap()
    }

    fn commit(
        &mut self,
        wc: &mut WorkingCopy,
        message: &str,
    ) -> Result<graftwood_client::workcopy::Committed, WorkError> {
        wc.commit(
            &mut self.client,
            &CommitSpec {
                message: message.into(),
                author: "Ada <ada@example.com>".into(),
                paths: None,
                allow_empty: false,
            },
        )
    }
}

const REG: FileMode = FileMode::Regular;

fn first(env: &mut Env) -> ChangesetId {
    env.seed(
        None,
        &[
            ("README.md", "readme\n", REG),
            ("src/lib.rs", "pub fn one() {}\n", REG),
            ("src/util/mod.rs", "util\n", REG),
            ("docs/guide.md", "guide\n", REG),
        ],
        &[],
    )
}

fn names(changes: &[WorkChange]) -> Vec<String> {
    changes
        .iter()
        .map(|c| match c {
            WorkChange::Modified { path, .. } => format!("M {path}"),
            WorkChange::Added { path, .. } => format!("A {path}"),
            WorkChange::Deleted { path } => format!("D {path}"),
        })
        .collect()
}

#[test]
fn edit_commit_and_the_server_has_exactly_that_changeset() {
    let mut env = Env::new();
    let v1 = first(&mut env);
    let mut wc = env.checkout(&v1, &[]);

    fs::write(
        env.root.join("src/lib.rs"),
        "pub fn one() {}\npub fn two() {}\n",
    )
    .unwrap();
    fs::remove_file(env.root.join("README.md")).unwrap();
    fs::write(env.root.join("NEW.md"), "new\n").unwrap();
    let done = env.commit(&mut wc, "work in progress").unwrap();

    assert_eq!(
        names(&done.changes),
        ["A NEW.md", "D README.md", "M src/lib.rs"]
    );
    let changeset = env
        .client
        .get_changeset(&repo(), &done.changeset.id)
        .unwrap()
        .unwrap();
    assert_eq!(changeset.parents(), [v1]);
    assert_eq!(changeset.message(), "work in progress");
    assert_eq!(changeset.author(), "Ada <ada@example.com>");
    assert_eq!(changeset.changes().len(), 3);

    // The working copy is now based on it and is clean, and says so after a
    // restart too.
    assert_eq!(wc.base().unwrap(), Some(done.changeset.id));
    assert!(wc.status().unwrap().is_clean());
    assert!(
        WorkingCopy::open(&env.root)
            .unwrap()
            .status()
            .unwrap()
            .is_clean()
    );

    // And the server's tree for it is what is on disk.
    let tree = env
        .client
        .get_root_tree(&repo(), &done.changeset.id)
        .unwrap()
        .unwrap();
    assert_eq!(wc.base_tree().unwrap(), Some(tree));
}

#[test]
fn a_second_commit_builds_on_the_first() {
    let mut env = Env::new();
    let v1 = first(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    fs::write(env.root.join("docs/guide.md"), "guide v2\n").unwrap();
    let one = env.commit(&mut wc, "one").unwrap().changeset.id;
    fs::write(env.root.join("docs/guide.md"), "guide v3\n").unwrap();
    let two = env.commit(&mut wc, "two").unwrap().changeset.id;
    let second = env.client.get_changeset(&repo(), &two).unwrap().unwrap();
    assert_eq!(second.parents(), [one]);
    assert_eq!(second.changes().len(), 1);
}

#[test]
fn only_content_the_server_lacks_is_uploaded() {
    let mut env = Env::new();
    let v1 = first(&mut env);
    let mut wc = env.checkout(&v1, &[]);

    fs::write(env.root.join("src/lib.rs"), "something new\n").unwrap();
    let before = env.client.requests_sent();
    env.commit(&mut wc, "a").unwrap();
    // Which are missing, one upload, create, then the new tree.
    assert_eq!(env.client.requests_sent() - before, 4);

    // Content the server already has (the original text) needs no upload.
    fs::write(env.root.join("src/lib.rs"), "pub fn one() {}\n").unwrap();
    let before = env.client.requests_sent();
    env.commit(&mut wc, "b").unwrap();
    assert_eq!(env.client.requests_sent() - before, 3);
}

#[test]
fn modes_and_symlinks_survive_a_commit() {
    let mut env = Env::new();
    let v1 = first(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    fs::write(env.root.join("run.sh"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(env.root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("README.md", env.root.join("link")).unwrap();
    let done = env.commit(&mut wc, "modes").unwrap();
    let cs = env
        .client
        .get_changeset(&repo(), &done.changeset.id)
        .unwrap()
        .unwrap();
    let mode_of = |p: &str| {
        cs.changes().iter().find_map(|c| match c {
            Change::Upsert { path, mode, .. } if path.as_str() == p => Some(*mode),
            _ => None,
        })
    };
    assert_eq!(mode_of("run.sh"), Some(FileMode::Executable));
    assert_eq!(mode_of("link"), Some(FileMode::Symlink));

    // A fresh checkout of the result has them.
    let other = tempfile::tempdir().unwrap();
    let mut remote = Remote::new(&mut env.client, &env.cache, repo());
    checkout(
        &other.path().join("again"),
        &repo(),
        None,
        &mut remote,
        &done.changeset.id,
        &[],
    )
    .unwrap();
    assert_eq!(
        fs::read_link(other.path().join("again/link")).unwrap(),
        Path::new("README.md")
    );
    assert_eq!(
        fs::metadata(other.path().join("again/run.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0o111
    );
}

#[test]
fn a_partial_commit_leaves_the_rest_as_changes() {
    let mut env = Env::new();
    let v1 = first(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    fs::write(env.root.join("src/lib.rs"), "changed\n").unwrap();
    fs::write(env.root.join("docs/guide.md"), "changed too\n").unwrap();
    fs::write(env.root.join("docs/new.md"), "new\n").unwrap();
    let done = wc
        .commit(
            &mut env.client,
            &CommitSpec {
                message: "docs only".into(),
                author: "a".into(),
                paths: Some(vec!["docs".into()]),
                allow_empty: false,
            },
        )
        .unwrap();
    assert_eq!(names(&done.changes), ["M docs/guide.md", "A docs/new.md"]);
    assert_eq!(
        names(&wc.status().unwrap().changes),
        ["M src/lib.rs"],
        "src/lib.rs is still waiting"
    );
}

#[test]
fn naming_an_ignored_file_commits_it_on_purpose() {
    let mut env = Env::new();
    let v1 = env.seed(
        None,
        &[(".gwignore", "*.cfg\n", REG), ("a.txt", "a\n", REG)],
        &[],
    );
    let mut wc = env.checkout(&v1, &[]);
    fs::write(env.root.join("local.cfg"), "keep me\n").unwrap();
    fs::write(env.root.join("b.txt"), "b\n").unwrap();
    assert_eq!(
        names(&wc.status().unwrap().changes),
        ["A b.txt"],
        "ignored files are not offered"
    );
    let done = wc
        .commit(
            &mut env.client,
            &CommitSpec {
                message: "on purpose".into(),
                author: "a".into(),
                paths: Some(vec!["local.cfg".into()]),
                allow_empty: false,
            },
        )
        .unwrap();
    assert_eq!(names(&done.changes), ["A local.cfg"]);
    assert_eq!(names(&wc.status().unwrap().changes), ["A b.txt"]);
}

#[test]
fn a_commit_from_a_sparse_working_copy_leaves_the_rest_of_the_repository_alone() {
    let mut env = Env::new();
    let v1 = first(&mut env);
    let mut wc = env.checkout(&v1, &["src"]);
    assert!(!env.root.join("docs").exists());
    fs::write(env.root.join("src/lib.rs"), "edited in a sparse copy\n").unwrap();
    let done = env.commit(&mut wc, "sparse edit").unwrap();

    // The whole tree on the server still has the docs.
    let tree = env
        .client
        .get_root_tree(&repo(), &done.changeset.id)
        .unwrap()
        .unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    let cache = DiskCache::open(cache_dir.path(), 1 << 22).unwrap();
    let mut remote = Remote::new(&mut env.client, &cache, repo());
    let files = remote
        .list_files(&tree, &graftwood_client::fetch::All)
        .unwrap();
    let paths: Vec<String> = files.iter().map(|(p, _)| p.to_string()).collect();
    assert!(
        paths.contains(&"docs/guide.md".to_owned()) && paths.contains(&"README.md".to_owned()),
        "{paths:?}"
    );
}

#[test]
fn commits_that_should_not_happen_are_refused() {
    let mut env = Env::new();
    let v1 = first(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    assert!(
        matches!(env.commit(&mut wc, "nothing"), Err(WorkError::Refused(m)) if m.contains("nothing to commit"))
    );
    fs::write(env.root.join("README.md"), "x\n").unwrap();
    assert!(
        matches!(env.commit(&mut wc, "  "), Err(WorkError::Refused(m)) if m.contains("message"))
    );
    // An empty commit is allowed when asked for.
    let empty = wc
        .commit(
            &mut env.client,
            &CommitSpec {
                message: "empty".into(),
                author: "a".into(),
                paths: Some(vec!["nothing-here".into()]),
                allow_empty: true,
            },
        )
        .unwrap();
    assert!(empty.changes.is_empty());
}

#[test]
fn a_file_that_cannot_be_committed_leaves_the_working_copy_as_it_was() {
    let mut env = Env::new();
    let v1 = first(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    // A file where the server has a directory is a change it cannot apply.
    fs::remove_dir_all(env.root.join("docs")).unwrap();
    fs::write(env.root.join("docs"), "now a file\n").unwrap();
    let err = env.commit(&mut wc, "bad").unwrap_err();
    assert!(matches!(err, WorkError::Client(_)), "{err}");
    assert_eq!(wc.base().unwrap(), Some(v1), "the base did not move");
    assert!(
        !wc.status().unwrap().is_clean(),
        "and the changes are still there to fix"
    );
}
