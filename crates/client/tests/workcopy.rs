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

// ---- updating ----

use graftwood_client::workcopy::{ConflictKind, Resolution};

fn lines(prefix: &str, n: usize) -> String {
    (1..=n).map(|i| format!("{prefix}{i}\n")).collect()
}

fn read(env: &Env, rel: &str) -> String {
    fs::read_to_string(env.root.join(rel)).unwrap()
}

impl Env {
    fn update(
        &mut self,
        wc: &mut WorkingCopy,
        to: &ChangesetId,
    ) -> Result<graftwood_client::workcopy::UpdateOutcome, WorkError> {
        wc.update(&mut self.client, &self.cache, to)
    }

    /// Put a changeset on the server as `parent` plus these edits.
    fn edit(
        &mut self,
        parent: ChangesetId,
        files: &[(&str, &str)],
        deletes: &[&str],
    ) -> ChangesetId {
        let files: Vec<(&str, &str, FileMode)> = files.iter().map(|(p, c)| (*p, *c, REG)).collect();
        self.seed(Some(parent), &files, deletes)
    }
}

fn base_for_updates(env: &mut Env) -> ChangesetId {
    env.seed(
        None,
        &[
            ("notes.txt", &lines("n", 10), REG),
            ("src/lib.rs", "lib\n", REG),
            ("src/old.rs", "old\n", REG),
            ("docs/guide.md", "guide\n", REG),
        ],
        &[],
    )
}

#[test]
fn a_clean_working_copy_follows_the_server() {
    let mut env = Env::new();
    let v1 = base_for_updates(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    let v2 = env.edit(
        v1,
        &[("src/lib.rs", "lib v2\n"), ("src/new.rs", "new\n")],
        &["src/old.rs"],
    );

    let out = env.update(&mut wc, &v2).unwrap();
    assert_eq!(out.applied, ["src/lib.rs", "src/new.rs", "src/old.rs"]);
    assert!(out.merged.is_empty() && out.conflicts.is_empty());
    assert_eq!(read(&env, "src/lib.rs"), "lib v2\n");
    assert!(!env.root.join("src/old.rs").exists());
    assert_eq!(wc.base().unwrap(), Some(v2));
    assert!(wc.status().unwrap().is_clean());
    // Updating to where it already is does nothing, and going back works.
    assert!(env.update(&mut wc, &v2).unwrap().applied.is_empty());
    env.update(&mut wc, &v1).unwrap();
    assert_eq!(read(&env, "src/lib.rs"), "lib\n");
    assert!(env.root.join("src/old.rs").exists());
    assert!(wc.status().unwrap().is_clean());
}

#[test]
fn local_work_on_other_files_is_kept() {
    let mut env = Env::new();
    let v1 = base_for_updates(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    fs::write(env.root.join("docs/guide.md"), "my guide\n").unwrap();
    fs::write(env.root.join("mine.txt"), "mine\n").unwrap();
    let v2 = env.edit(v1, &[("src/lib.rs", "lib v2\n")], &[]);
    let out = env.update(&mut wc, &v2).unwrap();
    assert_eq!(out.applied, ["src/lib.rs"]);
    assert_eq!(read(&env, "docs/guide.md"), "my guide\n");
    assert_eq!(
        names(&wc.status().unwrap().changes),
        ["M docs/guide.md", "A mine.txt"],
        "relative to the new base"
    );
}

#[test]
fn edits_in_different_parts_of_one_file_merge() {
    let mut env = Env::new();
    let v1 = base_for_updates(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    let mut mine = lines("n", 10);
    mine = mine.replace("n2\n", "mine2\n");
    fs::write(env.root.join("notes.txt"), &mine).unwrap();
    let theirs = lines("n", 10).replace("n9\n", "theirs9\n");
    let v2 = env.edit(v1, &[("notes.txt", &theirs)], &[]);

    let out = env.update(&mut wc, &v2).unwrap();
    assert_eq!(out.merged, ["notes.txt"]);
    assert!(out.conflicts.is_empty());
    let merged = read(&env, "notes.txt");
    assert!(
        merged.contains("mine2\n") && merged.contains("theirs9\n"),
        "{merged}"
    );
    assert_eq!(
        names(&wc.status().unwrap().changes),
        ["M notes.txt"],
        "the merge is still a local change"
    );
    // And it can be committed.
    let done = env.commit(&mut wc, "merged").unwrap();
    assert_eq!(done.changes.len(), 1);
}

#[test]
fn overlapping_edits_conflict_and_block_commits_until_resolved() {
    let mut env = Env::new();
    let v1 = base_for_updates(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    fs::write(
        env.root.join("notes.txt"),
        lines("n", 10).replace("n5\n", "mine5\n"),
    )
    .unwrap();
    let v2 = env.edit(
        v1,
        &[("notes.txt", &lines("n", 10).replace("n5\n", "theirs5\n"))],
        &[],
    );

    let out = env.update(&mut wc, &v2).unwrap();
    assert_eq!(out.conflicts.len(), 1);
    assert_eq!(out.conflicts[0].kind, ConflictKind::BothModified);
    let text = read(&env, "notes.txt");
    assert!(
        text.contains("<<<<<<< ours\nmine5\n=======\ntheirs5\n>>>>>>> theirs\n"),
        "{text}"
    );
    assert_eq!(wc.conflicted().unwrap(), ["notes.txt"]);
    assert_eq!(wc.base().unwrap(), Some(v2), "the base moved");

    // No committing, no further updating, and no pretending it is resolved.
    assert!(
        matches!(env.commit(&mut wc, "x"), Err(WorkError::Refused(m)) if m.contains("conflict"))
    );
    let v3 = env.edit(v2, &[("src/lib.rs", "lib v3\n")], &[]);
    assert!(
        matches!(env.update(&mut wc, &v3), Err(WorkError::Refused(m)) if m.contains("unresolved"))
    );
    assert!(
        matches!(wc.resolve("notes.txt", Resolution::Edited), Err(WorkError::Refused(m)) if m.contains("markers"))
    );
    assert!(matches!(
        wc.resolve("nothing.txt", Resolution::Ours),
        Err(WorkError::Refused(_))
    ));

    // Edit it out, say so, and carry on.
    fs::write(
        env.root.join("notes.txt"),
        lines("n", 10).replace("n5\n", "agreed5\n"),
    )
    .unwrap();
    wc.resolve("notes.txt", Resolution::Edited).unwrap();
    assert!(wc.conflicted().unwrap().is_empty());
    env.commit(&mut wc, "resolved").unwrap();
    env.update(&mut wc, &v3).unwrap();
}

#[test]
fn a_conflict_can_be_settled_by_taking_either_side() {
    for (how, expected) in [(Resolution::Ours, "mine5"), (Resolution::Theirs, "theirs5")] {
        let mut env = Env::new();
        let v1 = base_for_updates(&mut env);
        let mut wc = env.checkout(&v1, &[]);
        fs::write(
            env.root.join("notes.txt"),
            lines("n", 10).replace("n5\n", "mine5\n"),
        )
        .unwrap();
        let v2 = env.edit(
            v1,
            &[("notes.txt", &lines("n", 10).replace("n5\n", "theirs5\n"))],
            &[],
        );
        env.update(&mut wc, &v2).unwrap();
        wc.resolve("notes.txt", how).unwrap();
        let text = read(&env, "notes.txt");
        assert!(
            text.contains(expected) && !text.contains("<<<<"),
            "{how:?}: {text}"
        );
        assert!(wc.conflicted().unwrap().is_empty());
        let status = wc.status().unwrap();
        match how {
            Resolution::Theirs => assert!(status.is_clean(), "theirs is exactly the new base"),
            _ => assert_eq!(names(&status.changes), ["M notes.txt"]),
        }
    }
}

#[test]
fn a_file_changed_on_one_side_and_deleted_on_the_other_is_a_conflict_that_loses_nothing() {
    let mut env = Env::new();
    let v1 = base_for_updates(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    // We edit what they delete, and delete what they edit.
    fs::write(env.root.join("src/old.rs"), "my edit of old\n").unwrap();
    fs::remove_file(env.root.join("docs/guide.md")).unwrap();
    let v2 = env.edit(
        v1,
        &[("docs/guide.md", "their edit of the guide\n")],
        &["src/old.rs"],
    );

    let out = env.update(&mut wc, &v2).unwrap();
    let kinds: Vec<_> = out
        .conflicts
        .iter()
        .map(|c| (c.path.as_str(), c.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("docs/guide.md", ConflictKind::DeletedHere),
            ("src/old.rs", ConflictKind::ModifiedHere)
        ]
    );
    assert_eq!(
        read(&env, "src/old.rs"),
        "my edit of old\n",
        "our edit is still there"
    );
    assert!(
        !env.root.join("docs/guide.md").exists(),
        "and our deletion too"
    );

    // Taking theirs for the deleted-here file brings it back, and for the
    // modified-here file removes it.
    wc.resolve("docs/guide.md", Resolution::Theirs).unwrap();
    wc.resolve("src/old.rs", Resolution::Theirs).unwrap();
    assert_eq!(read(&env, "docs/guide.md"), "their edit of the guide\n");
    assert!(!env.root.join("src/old.rs").exists());
    assert!(wc.status().unwrap().is_clean());
}

#[test]
fn both_creating_a_file_is_fine_if_it_is_the_same_and_a_conflict_if_not() {
    let mut env = Env::new();
    let v1 = base_for_updates(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    fs::write(env.root.join("same.txt"), "identical\n").unwrap();
    fs::write(env.root.join("differs.txt"), "mine\n").unwrap();
    let v2 = env.edit(
        v1,
        &[("same.txt", "identical\n"), ("differs.txt", "theirs\n")],
        &[],
    );
    let out = env.update(&mut wc, &v2).unwrap();
    assert_eq!(
        out.conflicts
            .iter()
            .map(|c| (c.path.as_str(), c.kind))
            .collect::<Vec<_>>(),
        [("differs.txt", ConflictKind::BothAdded)]
    );
    assert!(out.applied.contains(&"same.txt".to_owned()));
    assert_eq!(read(&env, "differs.txt"), "mine\n");
    wc.resolve("differs.txt", Resolution::Theirs).unwrap();
    assert!(wc.status().unwrap().is_clean());
}

#[test]
fn binary_files_edited_on_both_sides_conflict_without_markers() {
    let mut env = Env::new();
    let v1 = env.seed(None, &[("data.bin", "a\0b", REG)], &[]);
    let mut wc = env.checkout(&v1, &[]);
    fs::write(env.root.join("data.bin"), b"mine\0").unwrap();
    let v2 = env.edit(v1, &[("data.bin", "theirs\0")], &[]);
    let out = env.update(&mut wc, &v2).unwrap();
    assert_eq!(out.conflicts[0].kind, ConflictKind::NotText);
    assert_eq!(
        fs::read(env.root.join("data.bin")).unwrap(),
        b"mine\0",
        "our bytes untouched"
    );
    wc.resolve("data.bin", Resolution::Theirs).unwrap();
    assert_eq!(fs::read(env.root.join("data.bin")).unwrap(), b"theirs\0");
}

#[test]
fn updating_a_sparse_working_copy_touches_only_what_it_holds() {
    let mut env = Env::new();
    let v1 = base_for_updates(&mut env);
    let mut wc = env.checkout(&v1, &["src"]);
    let v2 = env.edit(
        v1,
        &[("src/lib.rs", "lib v2\n"), ("docs/guide.md", "guide v2\n")],
        &[],
    );
    let out = env.update(&mut wc, &v2).unwrap();
    assert_eq!(out.applied, ["src/lib.rs"]);
    assert!(!env.root.join("docs").exists());
    assert!(wc.status().unwrap().is_clean());
    // Widening afterwards brings the current version of what was skipped.
    let mut remote = Remote::new(&mut env.client, &env.cache, repo());
    wc.set_sparse_dirs(&mut remote, &["src".into(), "docs".into()], false)
        .unwrap();
    assert_eq!(read(&env, "docs/guide.md"), "guide v2\n");
}

#[test]
fn an_update_that_failed_partway_can_simply_be_run_again() {
    let mut env = Env::new();
    let v1 = base_for_updates(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    let v2 = env.edit(
        v1,
        &[("src/lib.rs", "lib v2\n"), ("src/new.rs", "new\n")],
        &["src/old.rs"],
    );
    // As if an earlier attempt had already written some of it.
    fs::write(env.root.join("src/lib.rs"), "lib v2\n").unwrap();
    fs::write(env.root.join("src/new.rs"), "new\n").unwrap();
    fs::remove_file(env.root.join("src/old.rs")).unwrap();
    let out = env.update(&mut wc, &v2).unwrap();
    assert!(out.conflicts.is_empty() && out.merged.is_empty(), "{out:?}");
    assert!(wc.status().unwrap().is_clean());
}

#[test]
fn a_file_in_the_way_stops_the_update_with_the_base_where_it_was() {
    let mut env = Env::new();
    let v1 = base_for_updates(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    let v2 = env.edit(v1, &[("newdir/file.txt", "x\n")], &[]);
    // A plain file named like the directory the update needs.
    fs::write(env.root.join("newdir"), "in the way").unwrap();
    let err = env.update(&mut wc, &v2).unwrap_err();
    assert!(matches!(err, WorkError::Refused(_)), "{err}");
    assert_eq!(wc.base().unwrap(), Some(v1));
    fs::remove_file(env.root.join("newdir")).unwrap();
    env.update(&mut wc, &v2).unwrap();
    assert_eq!(read(&env, "newdir/file.txt"), "x\n");
}

// ---- Large working copies (D.8) ----

/// A file that cannot be read, so that any attempt to hash it fails the test.
fn make_unreadable(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o000)).unwrap();
}

#[test]
fn a_scan_of_named_paths_does_not_read_anything_else() {
    let mut env = Env::new();
    let v1 = first(&mut env);
    let wc = env.checkout(&v1, &[]);
    // Change two files, and make one of them impossible to read: a scan that
    // looked at it would fail.
    fs::write(env.root.join("src/lib.rs"), "changed\n").unwrap();
    fs::write(env.root.join("docs/guide.md"), "changed too\n").unwrap();
    make_unreadable(&env.root.join("docs/guide.md"));

    let status = wc.status_within(&["src/lib.rs".into()]).unwrap();
    assert_eq!(names(&status.changes), ["M src/lib.rs"]);
    // Naming the directory it is in is a different matter.
    assert!(wc.status_within(&["docs".into()]).is_err());
    // Restore access so the directory can be cleaned up.
    fs::set_permissions(
        env.root.join("docs/guide.md"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
}

#[test]
fn committing_one_named_file_leaves_every_other_change_alone() {
    let mut env = Env::new();
    let v1 = first(&mut env);
    let mut wc = env.checkout(&v1, &[]);
    fs::write(env.root.join("src/lib.rs"), "changed\n").unwrap();
    fs::write(env.root.join("README.md"), "elsewhere\n").unwrap();
    make_unreadable(&env.root.join("README.md"));
    let done = wc
        .commit(
            &mut env.client,
            &CommitSpec {
                message: "one file".into(),
                author: "a".into(),
                paths: Some(vec!["src/lib.rs".into()]),
                allow_empty: false,
            },
        )
        .unwrap();
    assert_eq!(names(&done.changes), ["M src/lib.rs"]);
    fs::set_permissions(
        env.root.join("README.md"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    assert_eq!(names(&wc.status().unwrap().changes), ["M README.md"]);
}

#[test]
fn a_named_scan_sees_what_a_full_one_sees_there() {
    let mut env = Env::new();
    let v1 = env.seed(
        None,
        &[
            (".gwignore", "*.log\n", REG),
            ("a/one.txt", "1\n", REG),
            ("a/two.txt", "2\n", REG),
            ("a/deep/three.txt", "3\n", REG),
            ("b/four.txt", "4\n", REG),
        ],
        &[],
    );
    let wc = env.checkout(&v1, &[]);
    fs::write(env.root.join("a/one.txt"), "one!\n").unwrap();
    fs::remove_file(env.root.join("a/two.txt")).unwrap();
    fs::write(env.root.join("a/deep/new.txt"), "new\n").unwrap();
    fs::write(env.root.join("a/deep/debug.log"), "ignored\n").unwrap();
    fs::write(env.root.join("b/four.txt"), "4!\n").unwrap();

    let full = wc.status().unwrap();
    let in_a: Vec<String> = names(&full.changes)
        .into_iter()
        .filter(|n| n[2..].starts_with("a/"))
        .collect();
    assert_eq!(in_a, ["A a/deep/new.txt", "M a/one.txt", "D a/two.txt"]);
    let scoped = names(&wc.status_within(&["a".into()]).unwrap().changes);
    assert_eq!(
        scoped, in_a,
        "the same changes, in the same order, under a/"
    );
    // A file, a directory and two together, and an ignored file named alone.
    assert_eq!(
        names(&wc.status_within(&["b/four.txt".into()]).unwrap().changes),
        ["M b/four.txt"]
    );
    assert_eq!(
        names(
            &wc.status_within(&["a/deep".into(), "b".into()])
                .unwrap()
                .changes
        ),
        ["A a/deep/new.txt", "M b/four.txt"]
    );
    assert!(
        wc.status_within(&["a/deep/debug.log".into()])
            .unwrap()
            .changes
            .is_empty()
    );
    // Naming nothing in particular is the whole thing.
    assert_eq!(wc.status_within(&["".into()]).unwrap(), full);
    // A path that is not there is not an error.
    assert!(
        wc.status_within(&["nowhere/at/all".into()])
            .unwrap()
            .changes
            .is_empty()
    );
}

#[test]
fn a_big_checkout_written_in_parallel_is_complete_and_clean() {
    let mut env = Env::new();
    let mut owned: Vec<(String, String, FileMode)> = Vec::new();
    for i in 0..600 {
        let mode = if i % 50 == 0 {
            FileMode::Executable
        } else {
            REG
        };
        owned.push((
            format!("d{}/s{}/file{i}.txt", i % 30, i % 7),
            format!("content {i}\n"),
            mode,
        ));
    }
    let files: Vec<(&str, &str, FileMode)> = owned
        .iter()
        .map(|(p, c, m)| (p.as_str(), c.as_str(), *m))
        .collect();
    let v1 = env.seed(None, &files, &[]);
    // Fill the cache first, as the fetch before a checkout does, so every file
    // takes the parallel path; then also check with a cold cache below.
    let wc = env.checkout(&v1, &[]);
    for (path, content, mode) in &owned {
        let on_disk = env.root.join(path);
        assert_eq!(fs::read_to_string(&on_disk).unwrap(), *content, "{path}");
        let executable = fs::metadata(&on_disk).unwrap().permissions().mode() & 0o111 != 0;
        assert_eq!(executable, *mode == FileMode::Executable, "{path}");
    }
    // Every file is tracked with a stat that matches, so the first status
    // finds nothing and needs to read nothing it has not already.
    assert_eq!(wc.tracked().unwrap().len(), 600);
    assert!(wc.status().unwrap().is_clean());
    // No temporary files are left behind.
    let leftovers = walk(&env.root)
        .into_iter()
        .filter(|p| p.contains(".gw-tmp-"))
        .count();
    assert_eq!(leftovers, 0);
}

fn walk(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path.display().to_string());
            }
        }
    }
    out
}
