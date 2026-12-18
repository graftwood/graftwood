//! Import and export against real git repositories covering the edge cases
//! (tasks 10.21 and 10.22).

mod common;

use std::path::Path;
use std::process::{Command, Stdio};

use common::*;
use graftwood_core::{Change, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::{MoveMode, NewChangeset};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "user.name", "Fixture User"]);
    git(dir, &["config", "user.email", "fixture@example.com"]);
    git(dir, &["config", "commit.gpgsign", "false"]);
}

fn commit(dir: &Path, message: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", message]);
}

fn executable(path: &Path) {
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

fn history(dir: &Path, rev: &str) -> Vec<String> {
    git(
        dir,
        &[
            "log",
            "--first-parent",
            "--reverse",
            "--format=%an <%ae>|%at|%s",
            rev,
        ],
    )
    .lines()
    .map(str::to_string)
    .collect()
}

fn parent_counts(dir: &Path, rev: &str) -> Vec<usize> {
    git(
        dir,
        &["log", "--first-parent", "--reverse", "--format=%P", rev],
    )
    .lines()
    .map(|line| line.split_whitespace().count())
    .collect()
}

#[test]
fn a_history_with_merges_modes_renames_and_an_empty_commit_round_trips() {
    let env = Env::new();
    let src = env.dir("src");
    init(&src);
    write(&src.join("README.md"), "readme\n");
    write(&src.join("run.sh"), "#!/bin/sh\n");
    executable(&src.join("run.sh"));
    std::os::unix::fs::symlink("README.md", src.join("link")).unwrap();
    write(&src.join("empty.txt"), "");
    write(&src.join("deep/a/b/c/d.txt"), "deep\n");
    write(&src.join("unicodé/文件.txt"), "unicode\n");
    write(&src.join("blob.bin"), &"x".repeat(64 * 1024));
    commit(&src, "root");

    write(&src.join("README.md"), "readme changed\n");
    std::fs::remove_file(src.join("link")).unwrap();
    git(&src, &["mv", "deep/a/b/c/d.txt", "moved.txt"]);
    commit(&src, "second");
    git(&src, &["commit", "-q", "--allow-empty", "-m", "empty"]);
    git(&src, &["branch", "release/1"]);
    git(&src, &["tag", "v1"]);
    git(&src, &["tag", "-a", "ann", "-m", "annotated"]);

    // A side branch, merged with --no-ff, so main has a merge commit.
    git(&src, &["checkout", "-q", "-b", "side", "main~2"]);
    write(&src.join("side.txt"), "side\n");
    commit(&src, "side");
    git(&src, &["checkout", "-q", "-b", "side2", "main~2"]);
    write(&src.join("side2.txt"), "side2\n");
    commit(&src, "side2");
    git(&src, &["checkout", "-q", "main"]);
    write(&src.join("main.txt"), "main\n");
    commit(&src, "main work");
    git(
        &src,
        &["merge", "-q", "--no-ff", "side", "side2", "-m", "octopus"],
    );

    let repo = [("GW_REPO", "roundtrip")];
    let imported = env.gw_in(
        env.work.path(),
        &["--json", "import", src.to_str().unwrap()],
        &repo,
    );
    assert_eq!(
        imported.code, 0,
        "import failed: {} {}",
        imported.out, imported.err
    );
    let verified = env.gw_in(
        env.work.path(),
        &[
            "--json",
            "verify-import",
            src.to_str().unwrap(),
            "--content",
            "4",
            "--blame",
            "3",
        ],
        &repo,
    );
    assert_eq!(
        verified.code, 0,
        "verify failed: {} {}",
        verified.out, verified.err
    );

    let dest = env.dir("dest");
    let exported = env.gw_in(
        env.work.path(),
        &["--json", "export", dest.to_str().unwrap(), "--init"],
        &repo,
    );
    assert_eq!(
        exported.code, 0,
        "export failed: {} {}",
        exported.out, exported.err
    );
    assert_eq!(
        exported.json()["commits"].as_u64().unwrap(),
        git(&src, &["rev-list", "--count", "main"])
            .parse::<u64>()
            .unwrap(),
        "shared history is written once across refs: {}",
        exported.out
    );

    // Trees, paths and modes are identical: git object IDs are content
    // addressed, so equal entries give equal trees.
    for branch in ["main", "release/1"] {
        let from_git = git(&src, &["ls-tree", "-r", branch]);
        let from_export = git(&dest, &["ls-tree", "-r", &format!("refs/heads/{branch}")]);
        assert_eq!(from_export, from_git, "{branch} tree");
    }

    // First-parent history, metadata and merge shape are kept.
    assert_eq!(history(&dest, "main"), history(&src, "main"));
    assert_eq!(parent_counts(&dest, "main"), parent_counts(&src, "main"));
    assert_eq!(
        git(&dest, &["rev-list", "--count", "main"]),
        git(&src, &["rev-list", "--count", "main"]),
        "the empty commit is kept"
    );
    assert!(history(&dest, "main").iter().any(|l| l.ends_with("empty")));
}

#[test]
fn a_submodule_fails_the_import_or_is_reported_skipped() {
    let env = Env::new();
    let src = env.dir("submodule");
    init(&src);
    write(&src.join("a.txt"), "one\n");
    commit(&src, "root");
    let head = git(&src, &["rev-parse", "HEAD"]);
    git(
        &src,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{head},sub"),
        ],
    );
    git(&src, &["commit", "-q", "-m", "submodule"]);

    let repo = [("GW_REPO", "submodule")];
    let refused = env.gw_in(
        env.work.path(),
        &["--json", "import", src.to_str().unwrap()],
        &repo,
    );
    assert_ne!(refused.code, 0, "{}", refused.out);
    assert!(
        refused.out.contains("submodule"),
        "the error names the submodule: {}",
        refused.out
    );

    let skipped = env.gw_in(
        env.work.path(),
        &[
            "--json",
            "import",
            src.to_str().unwrap(),
            "--skip-unrepresentable",
        ],
        &repo,
    );
    assert_eq!(
        skipped.code, 0,
        "skipping failed: {} {}",
        skipped.out, skipped.err
    );
    let omitted = skipped.json()["omitted"].as_array().unwrap().clone();
    assert!(
        omitted.iter().any(|o| o["path"] == "sub"),
        "the report names the omitted submodule: {}",
        skipped.out
    );
}

/// A small deterministic generator: a handful of histories with adds, edits,
/// deletes, empty commits and merges all round-trip.
#[test]
fn generated_histories_round_trip() {
    let env = Env::new();
    for seed in 0..4u64 {
        let src = env.dir(&format!("gen-{seed}"));
        init(&src);
        let mut state = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize
        };

        for n in 0..12 {
            let file = format!("f{}.txt", next() % 6);
            match next() % 6 {
                0 => {
                    let _ = std::fs::remove_file(src.join(&file));
                }
                1 => {
                    git(
                        &src,
                        &["commit", "-q", "--allow-empty", "-m", &format!("empty {n}")],
                    );
                }
                _ => {
                    write(
                        &src.join(&file),
                        &format!("seed {seed} commit {n} file {file}\n"),
                    );
                    commit(&src, &format!("commit {n}"));
                }
            }
            if n == 5 {
                git(&src, &["checkout", "-q", "-b", "side", "HEAD~2"]);
                write(&src.join("side.txt"), &format!("side {seed}\n"));
                commit(&src, "side");
                git(&src, &["checkout", "-q", "main"]);
                git(&src, &["merge", "-q", "--no-ff", "side", "-m", "merge"]);
            }
        }

        let repo = format!("gen-{seed}");
        let env_vars = [("GW_REPO", repo.as_str())];
        for args in [
            vec!["--json", "import", src.to_str().unwrap()],
            vec!["--json", "verify-import", src.to_str().unwrap()],
        ] {
            let run = env.gw_in(env.work.path(), &args, &env_vars);
            assert_eq!(run.code, 0, "seed {seed} {args:?}: {} {}", run.out, run.err);
        }
        let dest = env.dir(&format!("gen-{seed}-dest"));
        let run = env.gw_in(
            env.work.path(),
            &["--json", "export", dest.to_str().unwrap(), "--init"],
            &env_vars,
        );
        assert_eq!(run.code, 0, "seed {seed} export: {} {}", run.out, run.err);
        assert_eq!(
            git(&dest, &["ls-tree", "-r", "main"]),
            git(&src, &["ls-tree", "-r", "main"]),
            "seed {seed} tree"
        );
        assert_eq!(history(&dest, "main"), history(&src, "main"), "seed {seed}");
    }
}

#[test]
fn an_oversized_blob_is_refused_or_reported_skipped() {
    let env = Env::new();
    let src = env.dir("oversize");
    init(&src);
    write(&src.join("small.txt"), "small\n");
    write(&src.join("big.txt"), &"x".repeat(20));
    commit(&src, "root");

    let repo = [("GW_REPO", "oversize")];
    let refused = env.gw_in(
        env.work.path(),
        &[
            "--json",
            "import",
            src.to_str().unwrap(),
            "--max-blob-bytes",
            "10",
        ],
        &repo,
    );
    assert_ne!(refused.code, 0, "{}", refused.out);
    assert!(
        refused.out.contains("larger than") || refused.out.contains("over the"),
        "{}",
        refused.out
    );

    let skipped = env.gw_in(
        env.work.path(),
        &[
            "--json",
            "import",
            src.to_str().unwrap(),
            "--max-blob-bytes",
            "10",
            "--skip-unrepresentable",
        ],
        &repo,
    );
    assert_eq!(
        skipped.code, 0,
        "skip failed: {} {}",
        skipped.out, skipped.err
    );
    let omitted = skipped.json()["omitted"].as_array().unwrap().clone();
    assert!(
        omitted.iter().any(|o| o["path"] == "big.txt"),
        "{}",
        skipped.out
    );
}

#[test]
fn an_import_can_fetch_a_remote() {
    let env = Env::new();
    let src = env.dir("remote-src");
    init(&src);
    write(&src.join("a.txt"), "one\n");
    commit(&src, "root");

    let imported = env.gw_in(
        env.work.path(),
        &["--json", "import", "--remote", src.to_str().unwrap()],
        &[("GW_REPO", "remote")],
    );
    assert_eq!(
        imported.code, 0,
        "remote import failed: {} {}",
        imported.out, imported.err
    );
    assert_eq!(imported.json()["commits"], 1, "{}", imported.out);
}

#[test]
fn lfs_pointers_and_converted_metadata_are_reported() {
    let env = Env::new();
    let src = env.dir("lfs-meta");
    init(&src);
    write(&src.join("a.txt"), "one\n");
    commit(&src, "root");
    let head = git(&src, &["rev-parse", "HEAD"]);
    write(
        &src.join("lfs.bin"),
        "version https://git-lfs.github.com/spec/v1\noid sha256:abc\nsize 3\n",
    );
    commit(&src, "lfs");

    let tree = git(&src, &["write-tree"]);
    let raw = env.dir("raw-commit");
    let mut bytes = format!(
        "tree {tree}\nparent {head}\nauthor T <t@example.com> 1 +0000\ncommitter T <t@example.com> 1 +0000\n\n"
    )
    .into_bytes();
    bytes.extend_from_slice(&[0xff, b'\n']);
    std::fs::write(&raw, bytes).unwrap();
    let bad = Command::new("git")
        .arg("-C")
        .arg(&src)
        .args(["hash-object", "-t", "commit", "-w", "--stdin"])
        .stdin(Stdio::from(std::fs::File::open(&raw).unwrap()))
        .output()
        .unwrap();
    assert!(
        bad.status.success(),
        "{}",
        String::from_utf8_lossy(&bad.stderr)
    );
    let bad = String::from_utf8_lossy(&bad.stdout).trim().to_string();
    git(&src, &["update-ref", "refs/heads/main", &bad]);

    let imported = env.gw_in(
        env.work.path(),
        &["--json", "import", src.to_str().unwrap()],
        &[("GW_REPO", "lfs-meta")],
    );
    assert_eq!(
        imported.code, 0,
        "import failed: {} {}",
        imported.out, imported.err
    );
    let lfs = imported.json()["lfs"].as_array().unwrap().clone();
    assert!(lfs.iter().any(|p| p == "lfs.bin"), "{}", imported.out);
    let converted = imported.json()["converted"].as_array().unwrap().clone();
    assert!(
        converted
            .iter()
            .any(|c| c["what"].as_str().unwrap_or("").contains("non-UTF-8")),
        "{}",
        imported.out
    );
}

#[test]
fn paths_that_differ_only_in_case_are_reported() {
    let env = Env::new();
    let src = env.dir("case");
    init(&src);
    git(&src, &["config", "core.ignorecase", "false"]);
    write(&src.join("payload"), "same\n");
    let blob = git(&src, &["hash-object", "-w", "payload"]);
    git(
        &src,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{blob},README.md"),
        ],
    );
    git(
        &src,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("100644,{blob},Readme.md"),
        ],
    );
    let tree = git(&src, &["write-tree"]);
    let root = git(&src, &["commit-tree", &tree, "-m", "case"]);
    git(&src, &["update-ref", "refs/heads/main", &root]);

    let imported = env.gw_in(
        env.work.path(),
        &["--json", "import", src.to_str().unwrap()],
        &[("GW_REPO", "case")],
    );
    assert_eq!(
        imported.code, 0,
        "import failed: {} {}",
        imported.out, imported.err
    );
    let collisions = imported.json()["case_collisions"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(collisions.len(), 1, "{}", imported.out);
}

#[test]
fn an_all_refs_import_leaves_unmoved_branches_up_to_date() {
    let env = Env::new();
    let src = env.dir("all-refs");
    init(&src);
    write(&src.join("a.txt"), "one\n");
    commit(&src, "root");
    git(&src, &["checkout", "-q", "-b", "feature"]);
    write(&src.join("f.txt"), "feature\n");
    commit(&src, "feature");
    git(&src, &["checkout", "-q", "main"]);

    let repo = [("GW_REPO", "all-refs")];
    let first = env.gw_in(
        env.work.path(),
        &["--json", "import", src.to_str().unwrap(), "--all-refs"],
        &repo,
    );
    assert_eq!(first.code, 0, "{} {}", first.out, first.err);
    assert_eq!(first.json()["commits"], 2, "{}", first.out);

    let second = env.gw_in(
        env.work.path(),
        &["--json", "import", src.to_str().unwrap(), "--all-refs"],
        &repo,
    );
    assert_eq!(second.code, 0, "{} {}", second.out, second.err);
    assert_eq!(second.json()["up_to_date"], true, "{}", second.out);
    assert_eq!(second.json()["commits"], 0, "{}", second.out);
}

/// Import keeps the author, message and time, but not the committer, so a
/// re-export has a new object ID even when the tree is identical (ADR 0073).
#[test]
fn an_imported_commit_has_a_new_object_id_on_export() {
    let env = Env::new();
    let src = env.dir("identity-src");
    init(&src);
    write(&src.join("a.txt"), "one\n");
    git(&src, &["add", "-A"]);
    let out = Command::new("git")
        .arg("-C")
        .arg(&src)
        .args(["commit", "-q", "-m", "root"])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_COMMITTER_NAME", "Different Committer")
        .env("GIT_COMMITTER_EMAIL", "different@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "commit: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let source = git(&src, &["rev-parse", "HEAD"]);

    let repo = [("GW_REPO", "identity")];
    assert_eq!(
        env.gw_in(env.work.path(), &["import", src.to_str().unwrap()], &repo)
            .code,
        0
    );
    let dest = env.dir("identity-dest");
    assert_eq!(
        env.gw_in(
            env.work.path(),
            &["export", dest.to_str().unwrap(), "--init"],
            &repo,
        )
        .code,
        0
    );

    let exported = git(&dest, &["rev-parse", "refs/heads/main"]);
    assert_ne!(source, exported, "committer is not kept, so the ID changes");
    assert_eq!(
        git(&dest, &["ls-tree", "-r", "main"]),
        git(&src, &["ls-tree", "-r", "main"])
    );
    assert_eq!(history(&dest, "main"), history(&src, "main"));
}

/// A history created in graftwood, exported to git and imported back keeps
/// the same changeset IDs: every field a changeset has is written and read.
#[test]
fn a_native_history_round_trips_with_the_same_changeset_ids() {
    let env = Env::new();
    let repo = RepoId::new("native").unwrap();
    let main = RefName::new("main").unwrap();
    let mut c = env.client();

    let first_blob = c.upload_blob(&repo, b"one\n").unwrap();
    let first = c
        .create_changeset(
            &repo,
            NewChangeset {
                parents: vec![],
                changes: vec![Change::Upsert {
                    path: RepoPath::new("a.txt").unwrap(),
                    blob: first_blob,
                    mode: FileMode::Regular,
                }],
                author: "Native <native@example.com>".into(),
                message: "first".into(),
                timestamp_secs: 10,
            },
        )
        .unwrap();
    c.move_ref(&repo, &main, None, first.id, MoveMode::FastForwardOnly)
        .unwrap();

    let second_blob = c.upload_blob(&repo, b"two\n").unwrap();
    let second = c
        .create_changeset(
            &repo,
            NewChangeset {
                parents: vec![first.id],
                changes: vec![Change::Upsert {
                    path: RepoPath::new("b.txt").unwrap(),
                    blob: second_blob,
                    mode: FileMode::Executable,
                }],
                author: "Native <native@example.com>".into(),
                message: "second".into(),
                timestamp_secs: 20,
            },
        )
        .unwrap();
    c.move_ref(
        &repo,
        &main,
        Some(first.id),
        second.id,
        MoveMode::FastForwardOnly,
    )
    .unwrap();

    let dest = env.dir("native-dest");
    let exported = env.gw_in(
        env.work.path(),
        &["--json", "export", dest.to_str().unwrap(), "--init"],
        &[("GW_REPO", "native")],
    );
    assert_eq!(
        exported.code, 0,
        "export failed: {} {}",
        exported.out, exported.err
    );
    let imported = env.gw_in(
        env.work.path(),
        &["--json", "import", dest.to_str().unwrap()],
        &[("GW_REPO", "native-back")],
    );
    assert_eq!(
        imported.code, 0,
        "import failed: {} {}",
        imported.out, imported.err
    );

    let back = RepoId::new("native-back").unwrap();
    let mut c = env.client();
    let tip = c.get_ref(&back, &main).unwrap().unwrap();
    assert_eq!(tip, second.id, "the tip changeset ID is unchanged");
    assert_eq!(
        c.get_changeset(&back, &tip).unwrap().unwrap(),
        c.get_changeset(&repo, &second.id).unwrap().unwrap(),
        "every changeset field round-trips"
    );
}
