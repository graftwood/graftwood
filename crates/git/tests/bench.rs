//! A reader benchmark, run by hand (task 10.11).
//!
//! With `GW_IMPORT_BENCH_REPO` set to a real repository it measures that one;
//! otherwise it builds a synthetic history. Run:
//!
//! ```text
//! cargo test -p graftwood-git --test bench -- --ignored --nocapture
//! ```
//!
//! The last synthetic run (macOS arm64 laptop, debug build) read 300 commits
//! and 300 changes in 2.41 s (124 commits/s); building the fixture took most of
//! the ignored test's 11.7 s. A real repository is measured by setting
//! `GW_IMPORT_BENCH_REPO`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use graftwood_git::{
    GitRepository, RefTip, changeset_text, graftwood_ref, plan_import, translate_changes,
};

fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn synthetic(commits: usize) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Bench"]);
    git(dir.path(), &["config", "user.email", "bench@example.com"]);
    git(dir.path(), &["config", "commit.gpgsign", "false"]);
    for n in 0..commits {
        std::fs::write(dir.path().join(format!("f{n}.txt")), format!("{n}\n")).unwrap();
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", &format!("commit {n}")]);
    }
    dir
}

fn measure(path: &Path) {
    let started = Instant::now();
    let repo = GitRepository::open(path).unwrap();
    let refs = repo.refs().unwrap();
    let Some(main) = refs.iter().find(|r| graftwood_ref(&r.name).is_some()) else {
        println!("no main or release branch; nothing to measure");
        return;
    };
    let tip = main.commit_target().unwrap();
    let plan = plan_import(
        &repo,
        &[RefTip {
            name: main.name.clone(),
            current: tip,
            previous: None,
        }],
    )
    .unwrap();

    let mut commits = 0usize;
    let mut changes = 0usize;
    for commit in repo.commits(&plan.tips, &plan.stop).unwrap() {
        let commit = commit.unwrap();
        let translated = translate_changes(repo.raw_changes(&commit).unwrap(), true).unwrap();
        let _ = changeset_text(&commit);
        changes += translated.changes.len();
        commits += 1;
    }
    let seconds = started.elapsed().as_secs_f64();
    println!(
        "{commits} commits, {changes} changes in {:.2} s: {:.0} commits/s, {:.0} changes/s",
        seconds,
        commits as f64 / seconds,
        changes as f64 / seconds
    );
}

#[test]
#[ignore]
fn reads_and_translates_a_large_history() {
    if let Ok(path) = std::env::var("GW_IMPORT_BENCH_REPO") {
        measure(&PathBuf::from(path));
        return;
    }
    let dir = synthetic(300);
    measure(dir.path());
}
