//! The real `gw` binary against a real server.

mod common;

use std::process::Command;
use std::sync::Arc;

use common::*;
use graftwood_core::{Change, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::{MoveMode, NewChangeset};
use graftwood_server::net::StaticToken;

#[test]
fn the_everyday_loop_checkout_edit_diff_commit_land_log_blame() {
    let env = Env::new();
    let mut c = env.client();
    let v1 = publish(
        &mut c,
        None,
        &[
            ("README.md", "readme\n"),
            ("src/lib.rs", "one\ntwo\nthree\n"),
            ("src/old.rs", "old\n"),
        ],
        &[],
    );

    let out = env.gw(&["checkout", "main", "wc"]);
    assert_eq!(out.code, 0, "{}{}", out.out, out.err);
    assert!(out.out.contains("checked out 3 files"), "{}", out.out);
    let wc = env.dir("wc");
    assert_eq!(
        std::fs::read_to_string(wc.join("src/lib.rs")).unwrap(),
        "one\ntwo\nthree\n"
    );

    let status = env.gw_in(&wc, &["status"], &[]);
    assert_eq!(
        (status.code, status.out.contains("nothing changed")),
        (0, true),
        "{}",
        status.out
    );

    write(&wc.join("src/lib.rs"), "one\nTWO\nthree\nfour\n");
    write(&wc.join("NOTES.md"), "notes\n");
    std::fs::remove_file(wc.join("src/old.rs")).unwrap();
    let status = env.gw_in(&wc, &["status"], &[]);
    assert_eq!(
        status
            .out
            .lines()
            .filter(|l| l.len() > 2 && l.as_bytes()[1] == b' ')
            .map(|l| l[..1].to_owned())
            .collect::<Vec<_>>(),
        ["A", "M", "D"],
        "{}",
        status.out
    );

    let diff = env.gw_in(&wc, &["diff"], &[]);
    assert!(
        diff.out.contains("-two\n+TWO")
            && diff.out.contains("+four")
            && diff.out.contains("--- /dev/null"),
        "{}",
        diff.out
    );
    assert_eq!(
        env.gw_in(&wc, &["diff", "NOTES.md"], &[])
            .out
            .matches("@@ -")
            .count(),
        1,
        "a path limits the diff"
    );

    let commit = env.gw_in(&wc, &["commit", "-m", "Rework lib", "--land"], &[]);
    assert_eq!(commit.code, 0, "{}{}", commit.out, commit.err);
    assert!(commit.out.contains("landed on main"), "{}", commit.out);
    assert!(
        env.gw_in(&wc, &["status"], &[])
            .out
            .contains("nothing changed")
    );

    let mut c = env.client();
    let new_main = c.get_ref(&repo(), &main_ref()).unwrap().unwrap();
    assert_ne!(new_main, v1);

    let log = env.gw_in(&wc, &["log", "-n", "5"], &[]);
    assert!(
        log.out.lines().next().unwrap().contains("Rework lib")
            && log.out.contains("Ada <ada@example.com>"),
        "{}",
        log.out
    );
    assert_eq!(log.out.lines().count(), 2);
    let path_log = env.gw_in(&wc, &["log", "README.md"], &[]);
    assert_eq!(
        path_log.out.lines().count(),
        1,
        "README was only ever in the first changeset: {}",
        path_log.out
    );

    let blame = env.gw_in(&wc, &["blame", "src/lib.rs"], &[]);
    let rows: Vec<&str> = blame.out.lines().collect();
    assert_eq!(rows.len(), 4, "{}", blame.out);
    assert!(
        rows[0].contains("seed") && rows[0].ends_with("one"),
        "{}",
        rows[0]
    );
    assert!(
        rows[1].contains("Ada") && rows[1].ends_with("TWO"),
        "{}",
        rows[1]
    );

    let refs = env.gw_in(&wc, &["refs"], &[]);
    assert!(
        refs.out.contains(&new_main.to_hex()[..12]) && refs.out.contains("main"),
        "{}",
        refs.out
    );
}

#[test]
fn every_command_can_print_json_with_a_schema_and_its_name() {
    let env = Env::new();
    let mut c = env.client();
    publish(&mut c, None, &[("a.txt", "a\n"), ("d/b.txt", "b\n")], &[]);
    let wc = env.dir("wc");
    let checkout = env.gw(&["--json", "checkout", "main", "wc"]).json();
    assert_eq!(
        (checkout["schema"].as_u64(), checkout["command"].as_str()),
        (Some(1), Some("checkout"))
    );
    assert_eq!(checkout["files"], 2);

    write(&wc.join("a.txt"), "changed\n");
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["--json", "status"], "status"),
        (vec!["--json", "diff"], "diff"),
        (vec!["--json", "log"], "log"),
        (vec!["--json", "log", "a.txt"], "log"),
        (vec!["--json", "blame", "d/b.txt"], "blame"),
        (vec!["--json", "refs"], "refs"),
        (vec!["--json", "sparse", "list"], "sparse"),
        (vec!["--json", "update"], "update"),
        (vec!["--json", "commit", "-m", "m"], "commit"),
    ];
    for (args, name) in cases {
        let run = env.gw_in(&wc, &args, &[]);
        assert_eq!(run.code, 0, "{args:?}: {}{}", run.out, run.err);
        let v = run.json();
        assert_eq!(
            (v["schema"].as_u64(), v["command"].as_str()),
            (Some(1), Some(name)),
            "{args:?}"
        );
    }
    let status = env.gw_in(&wc, &["--json", "status"], &[]).json();
    assert_eq!(status["clean"], true);
    let log = env.gw_in(&wc, &["--json", "log"], &[]).json();
    assert_eq!(log["entries"][0]["message"], "m");
    assert_eq!(log["entries"][0]["author"], "Ada <ada@example.com>");
}

#[test]
fn updating_with_overlapping_edits_exits_3_and_blocks_commits_until_resolved() {
    let env = Env::new();
    let mut c = env.client();
    let text = "1\n2\n3\n4\n5\n6\n7\n8\n";
    let v1 = publish(&mut c, None, &[("f.txt", text)], &[]);
    env.gw(&["checkout", "main", "a"]);
    let a = env.dir("a");
    write(&a.join("f.txt"), "1\n2\n3\nmine\n5\n6\n7\n8\n");
    // Someone else lands a different change to the same line.
    publish(
        &mut c,
        Some(v1),
        &[("f.txt", "1\n2\n3\ntheirs\n5\n6\n7\n8\n")],
        &[],
    );

    let update = env.gw_in(&a, &["update"], &[]);
    assert_eq!(update.code, 3, "{}{}", update.out, update.err);
    assert!(update.out.contains("conflict: f.txt"), "{}", update.out);
    assert!(
        std::fs::read_to_string(a.join("f.txt"))
            .unwrap()
            .contains("<<<<<<< ours")
    );
    let status = env.gw_in(&a, &["--json", "status"], &[]).json();
    assert_eq!(status["conflicts"][0]["path"], "f.txt");

    let blocked = env.gw_in(&a, &["--json", "commit", "-m", "x"], &[]);
    assert_eq!(blocked.code, 7);
    let err = blocked.json();
    assert_eq!(err["error"]["kind"], "working_copy");
    assert!(
        err["error"]["next"]
            .as_str()
            .unwrap()
            .contains("gw resolve"),
        "{err}"
    );

    let unfinished = env.gw_in(&a, &["resolve", "f.txt"], &[]);
    assert_eq!(unfinished.code, 7, "markers are still in the file");
    let ok = env.gw_in(&a, &["resolve", "f.txt", "--theirs"], &[]);
    assert_eq!(ok.code, 0, "{}{}", ok.out, ok.err);
    assert!(
        env.gw_in(&a, &["status"], &[])
            .out
            .contains("nothing changed")
    );
}

#[test]
fn a_commit_that_cannot_land_cleanly_is_reported_as_conflicts() {
    let env = Env::new();
    let mut c = env.client();
    let v1 = publish(&mut c, None, &[("f.txt", "1\n2\n3\n")], &[]);
    env.gw(&["checkout", "main", "a"]);
    let a = env.dir("a");
    write(&a.join("f.txt"), "1\nmine\n3\n");
    publish(&mut c, Some(v1), &[("f.txt", "1\ntheirs\n3\n")], &[]);
    let run = env.gw_in(&a, &["commit", "-m", "mine", "--land"], &[]);
    assert_eq!(run.code, 3, "{}{}", run.out, run.err);
    assert!(
        run.out.contains("not landed") && run.out.contains("f.txt"),
        "{}",
        run.out
    );
}

#[test]
fn revert_and_rebase_work_through_the_server() {
    let env = Env::new();
    let mut c = env.client();
    let v1 = publish(&mut c, None, &[("a.txt", "a\n"), ("b.txt", "b\n")], &[]);
    let v2 = publish(&mut c, Some(v1), &[("a.txt", "a changed\n")], &[]);

    env.gw(&["checkout", &v1.to_hex(), "wc"]);
    let wc = env.dir("wc");
    let rebase = env.gw_in(&wc, &["--json", "rebase"], &[]);
    assert_eq!(rebase.code, 0, "{}{}", rebase.out, rebase.err);
    // v1 is an ancestor of main, so there is nothing to rebase.
    assert_eq!(rebase.json()["result"], "nothing_to_do");
    assert_eq!(env.gw_in(&wc, &["update"], &[]).code, 0);
    assert_eq!(
        std::fs::read_to_string(wc.join("a.txt")).unwrap(),
        "a changed\n"
    );

    let revert = env.gw_in(&wc, &["--json", "revert", &v2.to_hex()], &[]);
    assert_eq!(revert.code, 0, "{}{}", revert.out, revert.err);
    let reverted = revert.json()["changeset"].as_str().unwrap().to_owned();
    let land = env.gw_in(&wc, &["land", &reverted], &[]);
    assert_eq!(land.code, 0, "{}{}", land.out, land.err);
    assert_eq!(env.gw_in(&wc, &["update"], &[]).code, 0);
    assert_eq!(
        std::fs::read_to_string(wc.join("a.txt")).unwrap(),
        "a\n",
        "the revert undid the change"
    );
}

#[test]
fn a_sparse_checkout_and_changing_the_sparse_set() {
    let env = Env::new();
    let mut c = env.client();
    publish(
        &mut c,
        None,
        &[
            ("README.md", "r\n"),
            ("src/a.rs", "a\n"),
            ("docs/d.md", "d\n"),
        ],
        &[],
    );
    let out = env.gw(&["checkout", "main", "wc", "--sparse", "src"]);
    assert_eq!(out.code, 0, "{}{}", out.out, out.err);
    let wc = env.dir("wc");
    assert!(
        wc.join("src/a.rs").exists() && wc.join("README.md").exists() && !wc.join("docs").exists()
    );
    assert_eq!(env.gw_in(&wc, &["sparse", "list"], &[]).out.trim(), "src");
    assert_eq!(env.gw_in(&wc, &["sparse", "add", "docs"], &[]).code, 0);
    assert!(wc.join("docs/d.md").exists());
    assert_eq!(env.gw_in(&wc, &["sparse", "set"], &[]).code, 0);
    assert!(
        wc.join("src/a.rs").exists(),
        "an empty set means everything"
    );
}

#[test]
fn failures_have_stable_exit_codes_and_say_what_to_do() {
    let env = Env::new();
    let mut c = env.client();
    publish(&mut c, None, &[("a.txt", "a\n")], &[]);
    env.gw(&["checkout", "main", "wc"]);
    let wc = env.dir("wc");

    // Not a working copy.
    let out = env.gw(&["status"]);
    assert_eq!(out.code, 7);
    assert!(
        out.err.contains("not inside a working copy") && out.err.contains("next:"),
        "{}",
        out.err
    );

    // Nothing to commit.
    let nothing = env.gw_in(&wc, &["commit", "-m", "x"], &[]);
    assert_eq!(nothing.code, 7);
    assert!(nothing.err.contains("nothing to commit"), "{}", nothing.err);

    // Unknown ref and unknown changeset.
    assert_eq!(
        env.gw_in(&wc, &["log", "--rev", "no-such-ref"], &[]).code,
        6
    );
    assert_eq!(
        env.gw_in(&wc, &["log", "--rev", &"ab".repeat(32)], &[])
            .code,
        6
    );
    assert_eq!(env.gw_in(&wc, &["blame", "missing.txt"], &[]).code, 6);

    // Usage errors.
    assert_eq!(env.gw_in(&wc, &["log", "--rev", "a//b"], &[]).code, 2);
    assert_eq!(env.gw_in(&wc, &["frobnicate"], &[]).code, 2);
    let no_server = env.gw_in(env.work.path(), &["checkout", "main"], &[("GW_SERVER", "")]);
    assert_eq!(no_server.code, 2);
    assert!(
        no_server.err.contains("no server is configured") && no_server.err.contains("--server"),
        "{}",
        no_server.err
    );

    // Unreachable server.
    let down = env.gw_in(&wc, &["log"], &[("GW_SERVER", "127.0.0.1:1")]);
    assert_eq!(down.code, 4, "{}", down.err);
    let json = env
        .gw_in(&wc, &["--json", "log"], &[("GW_SERVER", "127.0.0.1:1")])
        .json();
    assert_eq!(
        (
            json["error"]["kind"].as_str(),
            json["error"]["exit_code"].as_u64()
        ),
        (Some("unavailable"), Some(4))
    );
}

#[test]
fn credentials_are_required_when_the_server_wants_them() {
    let env = Env::with(Arc::new(StaticToken::new("sesame")));
    let denied = env.gw(&["refs"]);
    assert_eq!(denied.code, 5, "{}", denied.err);
    assert!(denied.err.contains("GW_TOKEN"), "{}", denied.err);
    let ok = env.gw_in(env.work.path(), &["refs"], &[("GW_TOKEN", "sesame")]);
    assert_eq!(ok.code, 0, "{}{}", ok.out, ok.err);
    assert!(!ok.out.contains("sesame") && !ok.err.contains("sesame"));
}

// ---- the machine-readable contract (task 5.13) ----

#[test]
fn the_json_of_every_command_follows_the_published_schema_and_exit_codes_are_documented() {
    let env = Env::new();
    let schema = env.gw(&["schema"]).json();
    assert_eq!(schema["schema_version"], 1);
    let commands = schema["commands"].as_object().unwrap().clone();

    let mut c = env.client();
    let text = "1\n2\n3\n4\n5\n6\n";
    let v1 = publish(&mut c, None, &[("f.txt", text), ("d/g.txt", "g\n")], &[]);
    // `mount` serves until stopped, so tests/mount.rs checks its announcement.
    let mut seen: std::collections::BTreeSet<String> =
        ["schema".to_owned(), "mount".to_owned()].into();
    let mut check = |run: &Run, what: &str| {
        let v = run.json();
        assert_eq!(v["schema"], 1, "{what}");
        let command = v["command"]
            .as_str()
            .unwrap_or_else(|| panic!("{what}: no command in {v}"))
            .to_owned();
        conforms(&v, &commands[&command], &command);
        seen.insert(command);
    };

    check(&env.gw(&["--json", "checkout", "main", "a"]), "checkout");
    let a = env.dir("a");
    write(&a.join("f.txt"), "1\n2\n3\nmine\n5\n6\n");
    write(&a.join("new.txt"), "n\n");
    check(&env.gw_in(&a, &["--json", "status"], &[]), "status");
    check(&env.gw_in(&a, &["--json", "diff"], &[]), "diff");
    check(&env.gw_in(&a, &["--json", "restore", "d"], &[]), "restore");
    check(&env.gw_in(&a, &["--json", "log"], &[]), "log");
    check(&env.gw_in(&a, &["--json", "log", "f.txt"], &[]), "log path");
    check(
        &env.gw_in(&a, &["--json", "blame", "d/g.txt"], &[]),
        "blame",
    );
    check(&env.gw_in(&a, &["--json", "refs"], &[]), "refs");
    let tip = v1.to_hex();
    check(
        &env.gw_in(&a, &["--json", "compare", "main", &tip, "--patch"], &[]),
        "compare",
    );
    check(
        &env.gw_in(&a, &["--json", "merge-base", "main", &tip], &[]),
        "merge-base",
    );
    check(
        &env.gw_in(&a, &["--json", "is-ancestor", &tip, "main"], &[]),
        "is-ancestor",
    );
    check(
        &env.gw_in(&a, &["--json", "search", "**/*.txt"], &[]),
        "search",
    );
    check(
        &env.gw_in(&a, &["--json", "skill", "print"], &[]),
        "skill print",
    );
    check(
        &env.gw_in(&a, &["--json", "sparse", "list"], &[]),
        "sparse list",
    );
    check(
        &env.gw_in(&a, &["--json", "sparse", "set", "d"], &[]),
        "sparse set",
    );
    check(
        &env.gw_in(&a, &["--json", "sparse", "set"], &[]),
        "sparse unset",
    );
    // A conflict, then everything that follows from one.
    publish(
        &mut c,
        Some(v1),
        &[("f.txt", "1\n2\n3\ntheirs\n5\n6\n")],
        &[],
    );
    let update = env.gw_in(&a, &["--json", "update"], &[]);
    assert_eq!(update.code, 3);
    check(&update, "update with a conflict");
    check(
        &env.gw_in(&a, &["--json", "resolve", "f.txt", "--theirs"], &[]),
        "resolve",
    );
    check(
        &env.gw_in(&a, &["--json", "commit", "-m", "work", "--land"], &[]),
        "commit",
    );
    let main = c.get_ref(&repo(), &main_ref()).unwrap().unwrap().to_hex();
    check(&env.gw_in(&a, &["--json", "land", &main], &[]), "land");
    check(&env.gw_in(&a, &["--json", "rebase"], &[]), "rebase");
    check(&env.gw_in(&a, &["--json", "revert", &main], &[]), "revert");

    // Import a git repository into a separate repository.
    let src = env.dir("import-src");
    std::fs::create_dir_all(&src).unwrap();
    write(
        &src.join("a.txt"),
        "one
",
    );
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&src)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["config", "user.name", "Importer"]);
    git(&["config", "user.email", "import@example.com"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "root"]);
    git(&["branch", "release/1"]);
    let imported = env.gw_in(
        env.work.path(),
        &["--json", "import", src.to_str().unwrap()],
        &[("GW_REPO", "imported")],
    );
    assert_eq!(
        imported.code, 0,
        "import failed: {} {}",
        imported.out, imported.err
    );
    assert_eq!(imported.json()["commits"], 1, "{}", imported.out);
    check(&imported, "import");
    let again = env.gw_in(
        env.work.path(),
        &["--json", "import", src.to_str().unwrap()],
        &[("GW_REPO", "imported")],
    );
    assert_eq!(again.code, 0, "{} {}", again.out, again.err);
    assert_eq!(again.json()["up_to_date"], true, "{}", again.out);
    check(&again, "import");
    let verified = env.gw_in(
        env.work.path(),
        &["--json", "verify-import", src.to_str().unwrap()],
        &[("GW_REPO", "imported")],
    );
    assert_eq!(
        verified.code, 0,
        "verify-import failed: {} {}",
        verified.out, verified.err
    );
    check(&verified, "verify-import");
    let dest = env.dir("export-dest");
    let exported = env.gw_in(
        env.work.path(),
        &["--json", "export", dest.to_str().unwrap(), "--init"],
        &[("GW_REPO", "imported")],
    );
    assert_eq!(
        exported.code, 0,
        "export failed: {} {}",
        exported.out, exported.err
    );
    check(&exported, "export");
    let show = Command::new("git")
        .arg("-C")
        .arg(&dest)
        .args(["show", "HEAD:a.txt"])
        .output()
        .unwrap();
    assert!(
        show.status.success(),
        "{}",
        String::from_utf8_lossy(&show.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&show.stdout).trim(), "one");
    let release = Command::new("git")
        .arg("-C")
        .arg(&dest)
        .args(["show", "refs/heads/release/1:a.txt"])
        .output()
        .unwrap();
    assert!(
        release.status.success(),
        "release branch was not exported: {}",
        String::from_utf8_lossy(&release.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&release.stdout).trim(), "one");

    // A second changeset is exported incrementally, on top of the first.
    let imported_repo = RepoId::new("imported").unwrap();
    let main_ref = RefName::new("main").unwrap();
    let mut c = env.client();
    let tip = c.get_ref(&imported_repo, &main_ref).unwrap().unwrap();
    let blob = c.upload_blob(&imported_repo, b"two\n").unwrap();
    let second = c
        .create_changeset(
            &imported_repo,
            NewChangeset {
                parents: vec![tip],
                changes: vec![Change::Upsert {
                    path: RepoPath::new("b.txt").unwrap(),
                    blob,
                    mode: FileMode::Regular,
                }],
                author: "Ada <ada@example.com>".into(),
                message: "second".into(),
                timestamp_secs: 1_700_000_000,
            },
        )
        .unwrap();
    c.move_ref(
        &imported_repo,
        &main_ref,
        Some(tip),
        second.id,
        MoveMode::FastForwardOnly,
    )
    .unwrap();
    let incremental = env.gw_in(
        env.work.path(),
        &["--json", "export", dest.to_str().unwrap()],
        &[("GW_REPO", "imported")],
    );
    assert_eq!(
        incremental.code, 0,
        "incremental export failed: {} {}",
        incremental.out, incremental.err
    );
    assert_eq!(incremental.json()["commits"], 1, "{}", incremental.out);
    let show_b = Command::new("git")
        .arg("-C")
        .arg(&dest)
        .args(["show", "HEAD:b.txt"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&show_b.stdout).trim(), "two");
    let count = Command::new("git")
        .arg("-C")
        .arg(&dest)
        .args(["rev-list", "--count", "refs/heads/main"])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&count.stdout).trim(), "2");

    // Every command in the schema was seen producing conforming output.
    for name in commands.keys() {
        assert!(seen.contains(name), "no test produced output for {name}");
    }

    // Errors have one shape whatever went wrong.
    let error = env
        .gw_in(&a, &["--json", "log", "--rev", "nope"], &[])
        .json();
    assert_eq!(error["schema"], 1);
    conforms(&error["error"], &schema["error"]["error_fields"], "error");

    // The documented exit codes are the ones used.
    let codes = schema["exit_codes"].as_object().unwrap();
    assert_eq!(codes.len(), 9);
    for code in 0..=8 {
        assert!(
            codes.contains_key(&code.to_string()),
            "exit code {code} is not documented"
        );
    }
}

#[test]
fn gw_never_waits_for_input() {
    // With no terminal and nothing on stdin, every command finishes.
    let env = Env::new();
    let mut c = env.client();
    publish(&mut c, None, &[("a.txt", "a\n")], &[]);
    env.gw(&["checkout", "main", "a"]);
    let a = env.dir("a");
    write(&a.join("a.txt"), "changed\n");
    for args in [
        vec!["status"],
        vec!["diff"],
        vec!["commit", "-m", "m"],
        vec!["update"],
        vec!["refs"],
    ] {
        let mut cmd = Command::new(GW);
        cmd.env_clear()
            .env("HOME", env.home.path())
            .env("GW_SERVER", env.server.addr.to_string())
            .env("GW_REPO", "project")
            .current_dir(&a)
            .stdin(std::process::Stdio::null())
            .args(&args);
        let started = std::time::Instant::now();
        let out = cmd.output().unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "{args:?} took too long"
        );
        assert!(out.status.code().is_some(), "{args:?}");
    }
}

#[test]
fn restore_discards_edits_and_brings_back_deleted_files() {
    let env = Env::new();
    let mut c = env.client();
    publish(
        &mut c,
        None,
        &[("a.txt", "a\n"), ("d/b.txt", "b\n"), ("d/c.txt", "c\n")],
        &[],
    );
    env.gw(&["checkout", "main", "wc"]);
    let wc = env.dir("wc");
    write(&wc.join("a.txt"), "edited\n");
    std::fs::remove_file(wc.join("d/b.txt")).unwrap();
    write(&wc.join("d/c.txt"), "also edited\n");
    write(&wc.join("new.txt"), "keep me\n");

    let one = env.gw_in(&wc, &["restore", "a.txt"], &[]);
    assert_eq!(one.code, 0, "{}{}", one.out, one.err);
    assert_eq!(std::fs::read_to_string(wc.join("a.txt")).unwrap(), "a\n");
    let dir = env.gw_in(&wc, &["--json", "restore", "d"], &[]);
    assert_eq!(
        dir.json()["restored"],
        serde_json::json!(["d/b.txt", "d/c.txt"])
    );
    assert_eq!(std::fs::read_to_string(wc.join("d/b.txt")).unwrap(), "b\n");
    let status = env.gw_in(&wc, &["status"], &[]);
    assert!(
        status.out.contains("A new.txt") && !status.out.contains(" a.txt"),
        "{}",
        status.out
    );

    // An unchanged file restores to nothing, and a new file is not a thing to restore.
    assert!(
        env.gw_in(&wc, &["restore", "a.txt"], &[])
            .out
            .contains("nothing to restore")
    );
    let bad = env.gw_in(&wc, &["restore", "new.txt"], &[]);
    assert_eq!(bad.code, 7, "{}", bad.err);
    assert_eq!(
        std::fs::read_to_string(wc.join("new.txt")).unwrap(),
        "keep me\n",
        "never touched"
    );
    assert_eq!(
        env.gw_in(&wc, &["restore"], &[]).code,
        2,
        "naming nothing is a usage error"
    );
}

#[test]
fn unreachable_daemon_and_cache_tiers_fall_back_to_the_server() {
    let env = Env::new();
    let mut c = env.client();
    publish(
        &mut c,
        None,
        &[
            ("README.md", "r\n"),
            ("src/a.rs", "a\n"),
            ("docs/d.md", "d\n"),
        ],
        &[],
    );
    // Nothing listens on these, as if the node's daemon and the regional
    // cache were down.
    let tiers = [
        ("GW_DAEMON", "127.0.0.1:1"),
        ("GW_CACHE_TIER", "127.0.0.1:2"),
    ];
    let wc = env.dir("wc");
    let out = env.gw_in(
        env.work.path(),
        &["checkout", "main", "wc", "--sparse", "src"],
        &tiers,
    );
    assert_eq!(out.code, 0, "{}{}", out.out, out.err);
    assert!(wc.join("src/a.rs").exists());
    let out = env.gw_in(&wc, &["sparse", "add", "docs"], &tiers);
    assert_eq!(out.code, 0, "{}{}", out.out, out.err);
    assert!(wc.join("docs/d.md").exists());
    let out = env.gw_in(&wc, &["status"], &tiers);
    assert_eq!(out.code, 0, "{}{}", out.out, out.err);

    // A tier address that cannot be understood is a mistake worth reporting.
    let out = env.gw_in(
        env.work.path(),
        &["checkout", "main", "wc2"],
        &[("GW_DAEMON", "tls://")],
    );
    assert_ne!(out.code, 0);
    assert!(out.err.contains("daemon"), "{}", out.err);
}

// ---- questions for CI, with no working copy (task 7.4) ----

#[test]
fn ci_can_ask_what_a_change_did_without_any_checkout() {
    let env = Env::new();
    let mut c = env.client();
    let v1 = publish(
        &mut c,
        None,
        &[
            ("a.txt", "one\ntwo\n"),
            ("b.txt", "b\n"),
            ("d/c.txt", "c\n"),
        ],
        &[],
    );
    // A change that is not landed: the one CI is asked about.
    let changes = vec![
        upsert(&mut c, "a.txt", "one\nTWO\n"),
        upsert(&mut c, "new.txt", "new\n"),
        graftwood_core::Change::Delete {
            path: graftwood_core::RepoPath::new("d/c.txt").unwrap(),
        },
    ];
    let change = c
        .create_changeset(
            &repo(),
            graftwood_proto::NewChangeset {
                parents: vec![v1],
                changes,
                author: "Dev <dev@example.com>".into(),
                message: "the change".into(),
                timestamp_secs: 1_700_000_100,
            },
        )
        .unwrap()
        .id;
    // Meanwhile main moves on, with something unrelated.
    let main = publish(&mut c, Some(v1), &[("b.txt", "b changed\n")], &[]);

    // A directory with nothing in it: no checkout, no `.gw`, no config.
    let empty = env.dir("ci");
    std::fs::create_dir_all(&empty).unwrap();
    let change_id = change.to_hex();

    let compare = env.gw_in(&empty, &["--json", "compare", "main", &change_id], &[]);
    assert_eq!(compare.code, 0, "{}{}", compare.out, compare.err);
    let v = compare.json();
    assert_eq!(
        v["merge_base"],
        v1.to_hex(),
        "against where it left main, not main now"
    );
    let seen: Vec<(String, String)> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap().to_owned(),
                f["status"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("a.txt", "modified"),
            ("d/c.txt", "deleted"),
            ("new.txt", "added")
        ]
        .map(|(p, s)| (p.to_owned(), s.to_owned())),
        "b.txt changed on main, not in the change"
    );
    assert!(
        v["files"][0].get("diff").is_none(),
        "no patch unless asked for"
    );

    let patch = env.gw_in(&empty, &["compare", "main", &change_id, "--patch"], &[]);
    assert!(
        patch.out.contains("-two\n+TWO")
            && patch.out.contains("--- /dev/null")
            && patch.out.contains("+++ /dev/null"),
        "{}",
        patch.out
    );
    assert!(!patch.out.contains("b changed"));

    let base = env
        .gw_in(&empty, &["--json", "merge-base", "main", &change_id], &[])
        .json();
    assert_eq!(base["bases"], serde_json::json!([v1.to_hex()]));
    let yes = env
        .gw_in(
            &empty,
            &["--json", "is-ancestor", &v1.to_hex(), &change_id],
            &[],
        )
        .json();
    let no = env
        .gw_in(
            &empty,
            &["--json", "is-ancestor", &main.to_hex(), &change_id],
            &[],
        )
        .json();
    assert_eq!(
        (yes["is_ancestor"].as_bool(), no["is_ancestor"].as_bool()),
        (Some(true), Some(false))
    );

    // History and blame of the change itself, by its ID.
    let log = env
        .gw_in(
            &empty,
            &["--json", "log", "--rev", &change_id, "-n", "5"],
            &[],
        )
        .json();
    assert_eq!(log["entries"][0]["message"], "the change");
    assert_eq!(log["entries"].as_array().unwrap().len(), 2);
    let blame = env
        .gw_in(
            &empty,
            &["--json", "blame", "a.txt", "--rev", &change_id],
            &[],
        )
        .json();
    assert_eq!(blame["lines"][1]["author"], "Dev <dev@example.com>");
    assert_eq!(blame["lines"][0]["author"], "seed");

    let search = env
        .gw_in(
            &empty,
            &["--json", "search", "*.txt", "--rev", &change_id],
            &[],
        )
        .json();
    let names: Vec<&str> = search["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["a.txt", "b.txt", "new.txt"]);

    // Nothing was written next to the commands.
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);

    // A change that does nothing says so, and a stranger's history is "unrelated".
    let same = env
        .gw_in(&empty, &["--json", "compare", "main", "main"], &[])
        .json();
    assert_eq!(same["files"].as_array().unwrap().len(), 0);
    let missing = env.gw_in(&empty, &["--json", "compare", "main", "nope"], &[]);
    assert_eq!(missing.code, 6, "{}", missing.out);
}

fn upsert(
    client: &mut graftwood_client::Client,
    path: &str,
    content: &str,
) -> graftwood_core::Change {
    graftwood_core::Change::Upsert {
        path: graftwood_core::RepoPath::new(path).unwrap(),
        blob: client.upload_blob(&repo(), content.as_bytes()).unwrap(),
        mode: graftwood_core::FileMode::Regular,
    }
}

#[test]
fn version_reports_commit_and_build_date() {
    let env = Env::new();
    let run = env.gw(&["--version"]);
    assert_eq!(run.code, 0, "{} {}", run.out, run.err);
    assert!(run.out.contains(env!("CARGO_PKG_VERSION")), "{}", run.out);
    assert!(run.out.contains("commit"), "{}", run.out);
    assert!(run.out.contains("built"), "{}", run.out);
}

#[test]
fn generate_docs_writes_the_man_page_and_completions() {
    let env = Env::new();
    let dir = env.dir("generated-docs");
    let run = env.gw(&["docs", dir.to_str().unwrap()]);
    assert_eq!(run.code, 0, "{} {}", run.out, run.err);
    for name in ["gw.1", "gw.bash", "_gw", "gw.fish"] {
        let path = dir.join(name);
        let len = std::fs::metadata(&path).unwrap().len();
        assert!(len > 100, "{name} is only {len} bytes");
    }
    let man = std::fs::read_to_string(dir.join("gw.1")).unwrap();
    assert!(man.contains(".TH"), "not a man page: {man}");
    assert!(man.contains("gw"), "{man}");
}
