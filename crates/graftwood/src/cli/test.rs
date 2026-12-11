//! Unit tests for command parsing and dispatch.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{self, Write};

use clap::Parser;
use graftwood_core::PROTOCOL_VERSION;

use super::{Cli, Command, DEFAULT_AUTHOR, DEFAULT_REF, run};
use crate::Error;
use crate::ServerClient;
use crate::test_support::{history, real_server, scratch, unreachable_server};

fn output(cli: &Cli) -> String {
    let mut out = Vec::new();
    run(cli, &mut out).unwrap();
    String::from_utf8(out).unwrap()
}

#[test]
fn the_server_defaults_to_a_local_graftwood_server() {
    let cli = Cli::try_parse_from(["gw", "version"]).unwrap();
    assert_eq!(
        cli.server, None,
        "unset: the working copy's, the user's, or the default"
    );
    assert_eq!(cli.command, Command::Version);
}

#[test]
fn server_is_accepted_after_the_subcommand() {
    let cli = Cli::try_parse_from(["gw", "server-info", "--server", "http://h:1"]).unwrap();
    assert_eq!(cli.server.as_deref(), Some("http://h:1"));
    assert_eq!(cli.command, Command::ServerInfo);
}

#[test]
fn an_unknown_command_is_rejected() {
    assert!(Cli::try_parse_from(["gw", "frobnicate"]).is_err());
}

#[test]
fn version_prints_the_client_and_protocol_versions() {
    let cli = Cli::try_parse_from(["gw", "version"]).unwrap();
    let (major, minor) = PROTOCOL_VERSION;
    assert_eq!(
        output(&cli),
        format!(
            "gw {} (protocol {major}.{minor})\n",
            env!("CARGO_PKG_VERSION")
        )
    );
}

#[test]
fn server_info_prints_what_the_server_reports() {
    let base = real_server();
    let cli = Cli::try_parse_from(["gw", "--server", &base, "server-info"]).unwrap();
    let (major, minor) = PROTOCOL_VERSION;
    assert_eq!(
        output(&cli),
        format!(
            "{base}: graftwood-server {} (protocol {major}.{minor})\n",
            env!("CARGO_PKG_VERSION")
        )
    );
}

#[test]
fn server_info_fails_when_the_server_is_unreachable() {
    let cli =
        Cli::try_parse_from(["gw", "--server", &unreachable_server(), "server-info"]).unwrap();
    assert!(matches!(
        run(&cli, &mut Vec::new()),
        Err(Error::Request { .. })
    ));
}

struct BrokenPipe;

impl Write for BrokenPipe {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::from(io::ErrorKind::BrokenPipe))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failed_write_is_an_output_error() {
    let cli = Cli::try_parse_from(["gw", "version"]).unwrap();
    let error = run(&cli, &mut BrokenPipe).unwrap_err();
    assert!(matches!(error, Error::Output(_)));
    assert!(error.to_string().starts_with("cannot write output: "));

    let cli = Cli::try_parse_from(["gw", "--server", &real_server(), "server-info"]).unwrap();
    assert!(matches!(run(&cli, &mut BrokenPipe), Err(Error::Output(_))));
}

#[test]
fn import_commit_and_clone_run_from_the_command_line() {
    let base = real_server();
    let source = scratch("cli-source");
    std::fs::write(source.join("a.txt"), b"a").unwrap();
    let dir = source.to_str().unwrap();

    let cli = Cli::try_parse_from(["gw", "--server", &base, "import", dir]).unwrap();
    assert!(output(&cli).starts_with("imported 1 files as "));

    std::fs::write(source.join("b.txt"), b"b").unwrap();
    let cli = Cli::try_parse_from(["gw", "commit", "-m", "add b", "--dir", dir]).unwrap();
    assert!(output(&cli).starts_with("committed 1 changes as "));

    let dest = scratch("cli-clone").join("copy");
    let dest = dest.to_str().unwrap();
    let cli =
        Cli::try_parse_from(["gw", "--server", &base, "clone", dest, "--path", "b.txt"]).unwrap();
    assert!(output(&cli).starts_with("cloned 1 files of "));
}

#[test]
fn clone_rejects_an_invalid_path() {
    let cli = Cli::try_parse_from(["gw", "clone", "x", "--path", "../up"]).unwrap();
    assert!(matches!(run(&cli, &mut Vec::new()), Err(Error::Engine(_))));
}

#[test]
fn commands_default_their_ref_and_author() {
    let cli = Cli::try_parse_from(["gw", "import"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Import {
            dir: ".".into(),
            ref_name: DEFAULT_REF.to_owned(),
            message: "import".to_owned(),
            author: std::env::var("GRAFTWOOD_AUTHOR").unwrap_or_else(|_| DEFAULT_AUTHOR.to_owned()),
        }
    );
}

fn gw(args: &[&str]) -> String {
    output(&Cli::try_parse_from(std::iter::once("gw").chain(args.iter().copied())).unwrap())
}

#[test]
fn status_prints_one_line_per_change_and_nothing_when_clean() {
    let base = real_server();
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    let source = scratch("status-source");
    std::fs::write(source.join("a.txt"), b"a\n").unwrap();
    std::fs::write(source.join("b.txt"), b"b\n").unwrap();
    gw(&["--server", &base, "import", &dir(&source)]);
    assert_eq!(gw(&["status", "--dir", &dir(&source)]), "");

    std::fs::write(source.join("a.txt"), b"changed\n").unwrap();
    std::fs::remove_file(source.join("b.txt")).unwrap();
    std::fs::write(source.join("c.txt"), b"c\n").unwrap();
    assert_eq!(
        gw(&["status", "--dir", &dir(&source)]),
        "M a.txt\nD b.txt\nA c.txt\n"
    );
}

#[test]
fn status_verbose_says_how_the_tree_was_examined() {
    let base = real_server();
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    let source = scratch("verbose-source");
    std::fs::write(source.join("a.txt"), b"a\n").unwrap();
    gw(&["--server", &base, "import", &dir(&source)]);
    std::fs::write(source.join("b.txt"), b"b\n").unwrap();

    let direct = gw(&["--no-daemon", "status", "--verbose", "--dir", &dir(&source)]);
    assert_eq!(direct, "A b.txt\n# scanned the whole tree: no daemon\n");

    let socket = crate::test_support::daemon_for(&base);
    let sock = socket.to_str().unwrap();
    let through = gw(&[
        "--daemon",
        sock,
        "--journal-min-files",
        "0",
        "--server",
        &base,
        "status",
        "--verbose",
        "--dir",
        &dir(&source),
    ]);
    // The first look through a daemon has no token yet.
    assert_eq!(
        through,
        "A b.txt\n# scanned the whole tree: no token stored yet\n"
    );
}

#[test]
fn update_reports_what_it_took_in_and_what_collides() {
    let base = real_server();
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    let source = scratch("update-source");
    std::fs::write(source.join("a.txt"), b"a\n").unwrap();
    gw(&["--server", &base, "import", &dir(&source)]);
    let theirs = scratch("update-theirs");
    gw(&["--server", &base, "clone", &dir(&theirs)]);
    std::fs::write(theirs.join("a.txt"), b"theirs\n").unwrap();
    std::fs::write(theirs.join("b.txt"), b"b\n").unwrap();
    gw(&["commit", "-m", "theirs", "--dir", &dir(&theirs)]);

    assert_eq!(
        gw(&["update", "--dir", &dir(&theirs)]),
        "Already up to date\n"
    );
    std::fs::write(source.join("a.txt"), b"mine\n").unwrap();
    let cli = Cli::try_parse_from(["gw", "update", "--dir", &dir(&source)]).unwrap();
    let error = run(&cli, &mut Vec::new()).unwrap_err();
    assert!(matches!(error, Error::UpdateConflict { .. }), "{error:?}");
    assert!(error.to_string().contains("a.txt"), "{error}");

    std::fs::write(source.join("a.txt"), b"a\n").unwrap();
    let out = gw(&["update", "--dir", &dir(&source)]);
    assert!(out.starts_with("updated 2 changes to "), "{out}");
}

#[test]
fn log_prints_one_line_per_changeset() {
    let base = real_server();
    let h = history(&ServerClient::new(&base));
    let (merge, second, root) = (
        h.merge.to_string(),
        h.second.to_string(),
        h.root.to_string(),
    );
    assert_eq!(
        gw(&["--server", &base, "log"]),
        format!("{merge} merge\n{second} second\n{root} root\n")
    );
    assert_eq!(
        gw(&["--server", &base, "log", &second, "--until", &root]),
        format!("{second} second\n")
    );
    assert_eq!(
        gw(&["--server", &base, "log", "--path", "src"]),
        format!("{second} second\n{root} root\n")
    );
}

#[test]
fn diff_prints_one_line_per_change() {
    let base = real_server();
    let h = history(&ServerClient::new(&base));
    let side = h.side.to_string();
    assert_eq!(
        gw(&["--server", &base, "diff", &side, "main"]),
        "D side.txt\nU src/lib.rs\n"
    );
    assert_eq!(
        gw(&[
            "--server", &base, "diff", &side, "main", "--path", "src", "--path", "x"
        ]),
        "U src/lib.rs\n"
    );
}

#[test]
fn log_and_diff_default_and_check_their_arguments() {
    let cli = Cli::try_parse_from(["gw", "log"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Log {
            from: DEFAULT_REF.to_owned(),
            until: None,
            path: None,
        }
    );
    let bad = Cli::try_parse_from(["gw", "log", "--path", "a//b"]).unwrap();
    assert!(matches!(run(&bad, &mut Vec::new()), Err(Error::Engine(_))));
    let bad = Cli::try_parse_from(["gw", "diff", "a", "b", "--path", ".."]).unwrap();
    assert!(matches!(run(&bad, &mut Vec::new()), Err(Error::Engine(_))));
    assert!(Cli::try_parse_from(["gw", "diff", "a"]).is_err());
}

use crate::test_support::branch;

/// The changeset id on the first line of `gw` output.
fn first_id(text: &str) -> graftwood_core::ObjectId {
    text.lines().next().unwrap().parse().unwrap()
}

#[test]
fn land_revert_and_rebase_default_their_arguments() {
    let cli = Cli::try_parse_from(["gw", "land", "abc"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Land {
            changeset: "abc".to_owned(),
            ref_name: DEFAULT_REF.to_owned(),
        }
    );
    let cli = Cli::try_parse_from(["gw", "revert", "abc"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Revert {
            changeset: "abc".to_owned(),
            ref_name: DEFAULT_REF.to_owned(),
            message: None,
            author: std::env::var("GRAFTWOOD_AUTHOR").unwrap_or_else(|_| DEFAULT_AUTHOR.to_owned()),
        }
    );
    let cli =
        Cli::try_parse_from(["gw", "revert", "abc", "--ref", "release/1", "-m", "undo"]).unwrap();
    assert!(matches!(
        cli.command,
        Command::Revert { ref ref_name, message: Some(ref m), .. }
            if ref_name == "release/1" && m == "undo"
    ));
    let cli = Cli::try_parse_from(["gw", "rebase", "abc", "main"]).unwrap();
    assert_eq!(
        cli.command,
        Command::Rebase {
            changeset: "abc".to_owned(),
            onto: "main".to_owned(),
        }
    );
    assert!(Cli::try_parse_from(["gw", "rebase", "abc"]).is_err());
    assert!(Cli::try_parse_from(["gw", "land"]).is_err());
}

#[test]
fn rebase_prints_the_rebased_id() {
    let base = real_server();
    let client = ServerClient::new(&base);
    let h = history(&client);
    let mine = branch(&client, h.merge, "mine.txt", b"mine");
    let theirs = branch(&client, h.merge, "theirs.txt", b"theirs");

    let printed = gw(&[
        "--server",
        &base,
        "rebase",
        &mine.to_string(),
        &theirs.to_string(),
    ]);
    let rebased = first_id(&printed);
    assert_eq!(printed, format!("{rebased}\n"));
    assert_ne!(rebased, mine);
    assert_eq!(
        client.changeset(rebased).unwrap().changeset.parents,
        [theirs]
    );

    // A changeset already on its target prints itself; a ref name works.
    let printed = gw(&[
        "--server",
        &base,
        "rebase",
        &mine.to_string(),
        &h.merge.to_string(),
    ]);
    assert_eq!(printed, format!("{mine}\n"));
    let printed = gw(&["--server", &base, "rebase", &theirs.to_string(), "main"]);
    assert_eq!(printed, format!("{theirs}\n"));
}

#[test]
fn land_moves_the_ref_and_says_when_nothing_moved() {
    let base = real_server();
    let client = ServerClient::new(&base);
    let h = history(&client);
    let mine = branch(&client, h.merge, "mine.txt", b"mine");
    let theirs = branch(&client, h.merge, "theirs.txt", b"theirs");

    assert_eq!(
        gw(&["--server", &base, "land", &theirs.to_string()]),
        format!("landed {theirs} on main at version 2\n")
    );
    // `mine` lost the race, so a rebased copy lands.
    let printed = gw(&["--server", &base, "land", &mine.to_string()]);
    let tip = client.get_ref("main").unwrap();
    assert_eq!(tip.version, 3);
    assert_eq!(
        printed,
        format!("landed {} on main at version 3\n", tip.target)
    );
    assert_ne!(tip.target, mine);
    // Its content is there now.
    assert_eq!(
        gw(&["--server", &base, "land", &mine.to_string()]),
        format!("main already holds {}\n", tip.target)
    );
    // Another ref lands independently.
    client
        .update_ref("release", graftwood_core::UpdateRef::new(None, h.merge))
        .unwrap();
    let printed = gw(&[
        "--server",
        &base,
        "land",
        &theirs.to_string(),
        "--ref",
        "release",
    ]);
    assert_eq!(
        printed,
        format!("landed {theirs} on release at version 2\n")
    );
}

#[test]
fn a_conflicting_land_fails_with_the_paths() {
    let base = real_server();
    let client = ServerClient::new(&base);
    let h = history(&client);
    let mine = branch(&client, h.merge, "same.txt", b"mine");
    let theirs = branch(&client, h.merge, "same.txt", b"theirs");
    gw(&["--server", &base, "land", &theirs.to_string()]);
    let before = client.get_ref("main").unwrap();

    let cli = Cli::try_parse_from(["gw", "--server", &base, "land", &mine.to_string()]).unwrap();
    let error = run(&cli, &mut Vec::new()).unwrap_err();
    assert!(
        matches!(&error, Error::MergeConflict { paths, .. } if paths.len() == 1),
        "{error:?}"
    );
    assert!(error.to_string().ends_with("1 path conflicts: same.txt"));
    assert_eq!(client.get_ref("main").unwrap(), before);
}

#[test]
fn revert_undoes_a_changeset_on_the_ref_and_lands_it() {
    let base = real_server();
    let client = ServerClient::new(&base);
    let h = history(&client);
    let id = h.second.to_string();

    let printed = gw(&["--server", &base, "revert", &id, "--author", "bot"]);
    let tip = client.get_ref("main").unwrap();
    assert_eq!(
        printed,
        format!("reverted {id} as {} on main\n", tip.target)
    );
    let record = client.changeset(tip.target).unwrap();
    assert_eq!(record.changeset.author, "bot");
    // The default message quotes the subject, the first line only.
    assert_eq!(record.changeset.message, "Revert \"second\"");
    assert_eq!(record.changeset.metadata["reverts"], id);
    assert_eq!(
        client
            .read_file(
                tip.target,
                &graftwood_core::RepoPath::new("src/lib.rs").unwrap()
            )
            .unwrap(),
        b"v1"
    );

    // Done already: nothing to revert.
    assert_eq!(
        gw(&["--server", &base, "revert", &id]),
        format!("main already undoes {id}\n")
    );
}

#[test]
fn revert_takes_a_message_and_conflicts_with_later_edits() {
    let base = real_server();
    let client = ServerClient::new(&base);
    let h = history(&client);
    let edited = branch(&client, h.merge, "src/lib.rs", b"v3");
    gw(&["--server", &base, "land", &edited.to_string()]);
    let id = edited.to_string();
    gw(&["--server", &base, "revert", &id, "-m", "back out v3"]);
    let tip = client.get_ref("main").unwrap();
    assert_eq!(
        client.changeset(tip.target).unwrap().changeset.message,
        "back out v3"
    );

    // Edit the file again; reverting the first edit now conflicts.
    let again = branch(&client, tip.target, "src/lib.rs", b"v4");
    gw(&["--server", &base, "land", &again.to_string()]);
    let cli = Cli::try_parse_from(["gw", "--server", &base, "revert", &id]).unwrap();
    let error = run(&cli, &mut Vec::new()).unwrap_err();
    assert!(matches!(error, Error::MergeConflict { .. }), "{error:?}");
}

#[test]
fn revert_of_a_missing_ref_fails() {
    let base = real_server();
    let client = ServerClient::new(&base);
    let h = history(&client);
    let cli = Cli::try_parse_from([
        "gw",
        "--server",
        &base,
        "revert",
        &h.second.to_string(),
        "--ref",
        "nope",
    ])
    .unwrap();
    assert!(matches!(
        run(&cli, &mut Vec::new()),
        Err(Error::Server { status: 404, .. })
    ));
}

#[test]
fn commit_says_when_it_landed_rebased_and_what_it_took_in() {
    let base = real_server();
    let source = scratch("cli-race-source");
    std::fs::write(source.join("a.txt"), b"a").unwrap();
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    gw(&["--server", &base, "import", &dir(&source)]);
    let one = scratch("cli-race-one").join("copy");
    let two = scratch("cli-race-two").join("copy");
    for dest in [&one, &two] {
        gw(&["--server", &base, "clone", &dir(dest)]);
    }
    std::fs::write(one.join("one.txt"), b"1").unwrap();
    std::fs::write(two.join("two.txt"), b"2").unwrap();

    let first = gw(&["commit", "-m", "one", "--dir", &dir(&one)]);
    assert!(first.starts_with("committed 1 changes as "), "{first}");
    assert!(!first.contains("landed as"), "{first}");

    let second = gw(&["commit", "-m", "two", "--dir", &dir(&two)]);
    assert!(second.starts_with("committed 1 changes as "), "{second}");
    assert!(
        second.trim_end().ends_with("with 1 changes from others"),
        "{second}"
    );
    assert!(second.contains(", landed as "), "{second}");
    assert_eq!(std::fs::read(two.join("one.txt")).unwrap(), b"1");
}

#[test]
fn a_conflicting_commit_fails_with_the_paths_and_the_changeset() {
    let base = real_server();
    let source = scratch("cli-conflict-source");
    std::fs::write(source.join("a.txt"), b"a").unwrap();
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    gw(&["--server", &base, "import", &dir(&source)]);
    let one = scratch("cli-conflict-one").join("copy");
    let two = scratch("cli-conflict-two").join("copy");
    for dest in [&one, &two] {
        gw(&["--server", &base, "clone", &dir(dest)]);
    }
    std::fs::write(one.join("a.txt"), b"one").unwrap();
    std::fs::write(two.join("a.txt"), b"two").unwrap();
    gw(&["commit", "-m", "one", "--dir", &dir(&one)]);

    let cli = Cli::try_parse_from(["gw", "commit", "-m", "two", "--dir", &dir(&two)]).unwrap();
    let error = run(&cli, &mut Vec::new()).unwrap_err();
    assert!(matches!(error, Error::CommitConflict { .. }), "{error:?}");
    assert!(
        error.to_string().contains("1 path conflicts: a.txt"),
        "{error}"
    );
    // The working copy keeps the committer's own edit.
    assert_eq!(std::fs::read(two.join("a.txt")).unwrap(), b"two");
}

#[test]
fn git_import_takes_a_repository_and_its_options() {
    let cli = Cli::try_parse_from([
        "gw",
        "git",
        "import",
        "/some/repo",
        "--branch",
        "release",
        "--ref",
        "mirror",
        "--dry-run",
        "--strict",
        "--paths",
        "src",
        "--author-map",
        "authors.txt",
    ])
    .unwrap();
    assert_eq!(
        cli.command,
        Command::Git {
            command: super::GitCommand::Import {
                repo: "/some/repo".into(),
                branch: Some("release".to_owned()),
                ref_name: Some("mirror".to_owned()),
                dry_run: true,
                strict: true,
                paths: Some("src".to_owned()),
                author_map: Some("authors.txt".into()),
            }
        }
    );
    let plain = Cli::try_parse_from(["gw", "git", "import", "r"]).unwrap();
    assert_eq!(
        plain.command,
        Command::Git {
            command: super::GitCommand::Import {
                repo: "r".into(),
                branch: None,
                ref_name: None,
                dry_run: false,
                strict: false,
                paths: None,
                author_map: None,
            }
        }
    );
}

#[test]
fn git_export_takes_a_repository_and_its_options() {
    let cli = Cli::try_parse_from([
        "gw",
        "git",
        "export",
        "/some/repo",
        "--ref",
        "release",
        "--branch",
        "mirror",
        "--paths",
        "src",
        "--email-domain",
        "example.org",
        "--init",
        "--strict",
        "--verify",
        "--dry-run",
    ])
    .unwrap();
    assert_eq!(
        cli.command,
        Command::Git {
            command: super::GitCommand::Export {
                repo: "/some/repo".into(),
                ref_name: "release".to_owned(),
                branch: Some("mirror".to_owned()),
                paths: Some("src".to_owned()),
                email_domain: "example.org".to_owned(),
                init: true,
                strict: true,
                verify: true,
                dry_run: true,
            }
        }
    );
    let plain = Cli::try_parse_from(["gw", "git", "export", "r"]).unwrap();
    assert_eq!(
        plain.command,
        Command::Git {
            command: super::GitCommand::Export {
                repo: "r".into(),
                ref_name: "main".to_owned(),
                branch: None,
                paths: None,
                email_domain: "graftwood.invalid".to_owned(),
                init: false,
                strict: false,
                verify: false,
                dry_run: false,
            }
        }
    );
}

#[test]
fn restore_prints_one_line_per_path_changed_and_a_bare_restore_is_refused() {
    let base = real_server();
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    let source = scratch("restore-source");
    std::fs::write(source.join("a.txt"), b"a\n").unwrap();
    std::fs::write(source.join("b.txt"), b"b\n").unwrap();
    gw(&["--server", &base, "import", &dir(&source)]);
    std::fs::write(source.join("a.txt"), b"changed\n").unwrap();
    std::fs::write(source.join("c.txt"), b"c\n").unwrap();
    assert_eq!(
        gw(&["restore", "a.txt", "b.txt", "c.txt", "--dir", &dir(&source)]),
        "restored a.txt\nremoved c.txt\n",
        "the unchanged b.txt prints nothing"
    );
    assert_eq!(gw(&["status", "--dir", &dir(&source)]), "");
    assert!(
        Cli::try_parse_from(["gw", "restore"]).is_err(),
        "naming paths is the safety"
    );
}

/// Runs `gw --json ...` and parses its one line of output.
fn json(args: &[&str]) -> serde_json::Value {
    let text = gw(&[&["--json"][..], args].concat());
    assert!(
        text.ends_with('\n') && text.matches('\n').count() == 1,
        "one line: {text:?}"
    );
    serde_json::from_str(&text).unwrap()
}

fn json_error(args: &[&str]) -> (Error, serde_json::Value) {
    let cli = Cli::try_parse_from(
        std::iter::once("gw")
            .chain(["--json"])
            .chain(args.iter().copied()),
    )
    .unwrap();
    let mut out = Vec::new();
    let error = run(&cli, &mut out).unwrap_err();
    assert!(
        out.is_empty(),
        "a failure prints nothing on standard output"
    );
    let object: serde_json::Value = serde_json::from_str(&crate::error_json(&error)).unwrap();
    (error, object["error"].clone())
}

#[test]
fn every_working_loop_command_prints_its_document() {
    let base = real_server();
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    let source = scratch("json-source");
    std::fs::write(source.join("a.txt"), b"a\n").unwrap();
    std::fs::write(source.join("b.txt"), b"b\n").unwrap();
    gw(&["--server", &base, "import", &dir(&source)]);

    std::fs::write(source.join("a.txt"), b"changed\n").unwrap();
    std::fs::remove_file(source.join("b.txt")).unwrap();
    std::fs::write(source.join("c.txt"), b"c\n").unwrap();
    let status = json(&["status", "--dir", &dir(&source)]);
    assert_eq!(
        status,
        serde_json::json!({ "changes": [
            { "path": "a.txt", "change": "modified" },
            { "path": "b.txt", "change": "deleted" },
            { "path": "c.txt", "change": "added" },
        ]})
    );
    let verbose = json(&["status", "--verbose", "--no-daemon", "--dir", &dir(&source)]);
    assert!(
        verbose["basis"]
            .as_str()
            .unwrap()
            .starts_with("scanned the whole tree")
    );

    let restored = json(&["restore", "a.txt", "c.txt", "--dir", &dir(&source)]);
    assert_eq!(
        restored,
        serde_json::json!({ "paths": [
            { "path": "a.txt", "action": "restored" },
            { "path": "c.txt", "action": "removed" },
        ]})
    );
    assert_eq!(
        json(&["restore", "a.txt", "--dir", &dir(&source)]),
        serde_json::json!({ "paths": [] })
    );

    let committed = json(&["commit", "-m", "drop b", "--dir", &dir(&source)]);
    assert_eq!(committed["changes"], 1);
    assert_eq!(committed["updated"], 0);
    assert_eq!(committed["changeset"], committed["landed"]);
    assert_eq!(committed["changeset"].as_str().unwrap().len(), 64);

    let copy = scratch("json-clone").join("copy");
    let cloned = json(&["--server", &base, "clone", &dir(&copy)]);
    assert_eq!(cloned["files"], 1);
    assert_eq!(cloned["remote"], base.as_str());
    assert_eq!(cloned["dest"], dir(&copy));
    let up_to_date = json(&["update", "--dir", &dir(&copy)]);
    assert_eq!(up_to_date["up_to_date"], true);
    assert_eq!(up_to_date["changes"], 0);

    let log = json(&["--server", &base, "log"]);
    let entries = log["changesets"].as_array().unwrap();
    assert_eq!(entries.len(), 2, "the import and the commit");
    assert_eq!(entries[0]["message"], "drop b");
    assert_eq!(entries[0]["id"], committed["changeset"]);
    assert!(entries[0]["lsn"].as_u64().unwrap() > entries[1]["lsn"].as_u64().unwrap());
    let diff = json(&[
        "--server",
        &base,
        "diff",
        entries[1]["id"].as_str().unwrap(),
        "main",
    ]);
    assert_eq!(
        diff,
        serde_json::json!({ "changes": [{ "path": "b.txt", "change": "delete" }] })
    );
}

#[test]
fn a_rebased_commit_and_an_update_say_what_they_took_in() {
    let base = real_server();
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    let source = scratch("json-race-source");
    std::fs::write(source.join("a.txt"), b"a").unwrap();
    gw(&["--server", &base, "import", &dir(&source)]);
    let one = scratch("json-race-one").join("copy");
    let two = scratch("json-race-two").join("copy");
    for dest in [&one, &two] {
        gw(&["--server", &base, "clone", &dir(dest)]);
    }
    std::fs::write(one.join("one.txt"), b"1").unwrap();
    std::fs::write(two.join("two.txt"), b"2").unwrap();
    gw(&["commit", "-m", "one", "--dir", &dir(&one)]);
    let second = json(&["commit", "-m", "two", "--dir", &dir(&two)]);
    assert_eq!(second["updated"], 1);
    assert_ne!(
        second["changeset"], second["landed"],
        "rebased onto the other writer's commit"
    );
    let taken = json(&["update", "--dir", &dir(&one)]);
    assert_eq!(
        (taken["changes"].as_u64(), taken["up_to_date"].as_bool()),
        (Some(1), Some(false))
    );
}

#[test]
fn a_failure_prints_a_code_a_message_and_the_conflicting_paths() {
    let base = real_server();
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    let source = scratch("json-fail-source");
    std::fs::write(source.join("a.txt"), b"a\n").unwrap();
    gw(&["--server", &base, "import", &dir(&source)]);
    let one = scratch("json-fail-one").join("copy");
    let two = scratch("json-fail-two").join("copy");
    for dest in [&one, &two] {
        gw(&["--server", &base, "clone", &dir(dest)]);
    }
    std::fs::write(one.join("a.txt"), b"theirs\n").unwrap();
    gw(&["commit", "-m", "theirs", "--dir", &dir(&one)]);
    std::fs::write(two.join("a.txt"), b"mine\n").unwrap();

    let (error, object) = json_error(&["update", "--dir", &dir(&two)]);
    assert!(matches!(error, Error::UpdateConflict { .. }));
    assert_eq!(object["code"], "UpdateConflict");
    assert_eq!(object["paths"], serde_json::json!(["a.txt"]));
    assert!(
        object["message"]
            .as_str()
            .unwrap()
            .starts_with("cannot update: ")
    );

    let (_, nothing) = json_error(&["commit", "-m", "none", "--dir", &dir(&one)]);
    assert_eq!(nothing["code"], "NothingToCommit");
    assert!(
        nothing.get("paths").is_none(),
        "paths only where an error carries them"
    );
    let (_, missing) = json_error(&["status", "--dir", &dir(&scratch("json-not-a-copy"))]);
    assert_eq!(missing["code"], "NotAWorkingCopy");
    let (_, none) = json_error(&["restore", "nope.txt", "--dir", &dir(&two)]);
    assert_eq!(none["code"], "NothingToRestore");
    // A server's own code is passed through.
    let (_, server) = json_error(&["--server", &base, "log", "no-such-ref"]);
    assert_eq!(server["code"], "NotFound");
}

#[test]
fn a_command_without_a_json_form_refuses_it_and_does_nothing() {
    let source = scratch("json-unsupported");
    for args in [
        vec!["skill", "print"],
        vec!["skill", "install", "--dir", source.to_str().unwrap()],
        vec!["git", "import", source.to_str().unwrap()],
    ] {
        let (error, object) = json_error(&args);
        assert!(
            matches!(error, Error::JsonUnsupported { .. }),
            "{args:?}: {error}"
        );
        assert_eq!(object["code"], "JsonUnsupported");
    }
    assert!(
        std::fs::read_dir(&source).unwrap().next().is_none(),
        "skill install did not run"
    );
}

#[test]
fn the_remaining_commands_print_their_documents() {
    let base = real_server();
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    let version = json(&["version"]);
    assert_eq!(version["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        version["protocol"],
        serde_json::json!([PROTOCOL_VERSION.0, PROTOCOL_VERSION.1])
    );
    let info = json(&["--server", &base, "server-info"]);
    assert_eq!(info["server"], base.as_str());
    assert_eq!(info["protocol"], version["protocol"]);

    let source = scratch("json-rest-source");
    std::fs::write(source.join("a.txt"), b"a\n").unwrap();
    let imported = json(&["--server", &base, "import", &dir(&source)]);
    assert_eq!(
        (imported["files"].as_u64(), imported["ref"].as_str()),
        (Some(1), Some("main"))
    );

    // `remote` with a flag, and checked; the working copy's and `set` are in `tests/json.rs`,
    // which can run in a directory of its own.
    let flagged = json(&["--server", &base, "remote"]);
    assert_eq!(
        flagged,
        serde_json::json!({ "remote": base, "source": "flag" })
    );
    let checked = json(&["--server", &base, "remote", "check"]);
    assert_eq!(checked["server"], base.as_str());

    // `land`, `rebase`, and `revert` over a side changeset.
    let other = real_server();
    let client = ServerClient::new(other.clone());
    let h = history(&client);
    let mine = crate::test_support::branch(&client, h.merge, "mine.txt", b"mine");
    let theirs = crate::test_support::branch(&client, h.merge, "theirs.txt", b"theirs");
    let landed = json(&["--server", &other, "land", &theirs.to_string()]);
    assert_eq!(landed["ref"], "main");
    assert_eq!(landed["landed"], theirs.to_string());
    assert_eq!(landed["moved"], true);
    assert!(landed["version"].as_u64().is_some());
    let rebased = json(&[
        "--server",
        &other,
        "rebase",
        &mine.to_string(),
        &theirs.to_string(),
    ]);
    assert_eq!(rebased["id"].as_str().unwrap().len(), 64);
    assert_ne!(rebased["id"], mine.to_string());
    let reverted = json(&["--server", &other, "revert", &theirs.to_string()]);
    assert_eq!(reverted["reverted"], theirs.to_string());
    assert_eq!(reverted["moved"], true);
    assert!(reverted["landed"].is_string());
    let again = json(&["--server", &other, "revert", &theirs.to_string()]);
    assert_eq!(
        (again["moved"].as_bool(), again["landed"].is_null()),
        (Some(false), true)
    );
}
#[test]
fn every_error_has_a_code_and_only_conflicts_have_paths() {
    use graftwood_core::RepoPath;
    let path = |text: &str| RepoPath::new(text).unwrap();
    let errors = [
        (Error::NothingToCommit, "NothingToCommit", 0),
        (
            Error::NothingToRestore { path: "a".into() },
            "NothingToRestore",
            0,
        ),
        (
            Error::UpdateConflict {
                paths: vec![path("a"), path("b")],
            },
            "UpdateConflict",
            2,
        ),
        (
            Error::PathCollision {
                first: "A".into(),
                second: "a".into(),
            },
            "PathCollision",
            2,
        ),
        (Error::NotAWorkingCopy("x".into()), "NotAWorkingCopy", 0),
        (
            Error::JsonUnsupported { command: "import" },
            "JsonUnsupported",
            0,
        ),
        (
            Error::Server {
                url: "u".into(),
                status: 409,
                code: "RefConflict".into(),
                message: "m".into(),
                processed: None,
            },
            "RefConflict",
            0,
        ),
        (
            Error::from(graftwood_core::Error::LimitExceeded { limit: 3 }),
            "LimitExceeded",
            0,
        ),
    ];
    for (error, code, paths) in errors {
        assert_eq!(error.code(), code);
        assert_eq!(error.paths().len(), paths, "{code}");
    }
}

/// A server with one imported file and two working copies of it, `one` and `two`.
fn two_copies(name: &str) -> (String, std::path::PathBuf, std::path::PathBuf) {
    let base = real_server();
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    let source = scratch(&format!("{name}-source"));
    std::fs::write(source.join("a.txt"), b"a\n").unwrap();
    gw(&["--server", &base, "import", &dir(&source)]);
    let one = scratch(&format!("{name}-one")).join("copy");
    let two = scratch(&format!("{name}-two")).join("copy");
    for dest in [&one, &two] {
        gw(&["--server", &base, "clone", &dir(dest)]);
    }
    (base, one, two)
}

#[test]
fn a_commit_records_the_agent_context_it_was_given_and_show_reads_it_back() {
    let (base, one, _) = two_copies("meta-show");
    let dir = one.to_str().unwrap();
    std::fs::write(one.join("new.txt"), b"x\n").unwrap();
    gw(&[
        "commit",
        "-m",
        "add new\n\nwith a body",
        "--dir",
        dir,
        "--meta",
        "agent.model=claude-opus-5-5",
        "--meta",
        "agent.task=GW-142",
    ]);
    let shown = json(&["--server", &base, "show", "main"]);
    assert_eq!(shown["message"], "add new\n\nwith a body");
    assert_eq!(shown["author"], DEFAULT_AUTHOR);
    assert_eq!(shown["parents"].as_array().unwrap().len(), 1);
    assert_eq!(
        shown["metadata"],
        serde_json::json!({ "agent.model": "claude-opus-5-5", "agent.task": "GW-142" })
    );
    // The text form: header lines in order, the metadata, a blank line, then the message.
    let text = gw(&["--server", &base, "show", "main"]);
    let lines: Vec<&str> = text.lines().collect();
    assert!(lines[0].starts_with("changeset "), "{text}");
    assert_eq!(lines[1], format!("author {DEFAULT_AUTHOR}"));
    assert!(lines[2].starts_with("created_at "));
    assert!(lines[3].starts_with("parent "));
    assert_eq!(lines[4], "meta agent.model: claude-opus-5-5");
    assert_eq!(lines[5], "meta agent.task: GW-142");
    assert_eq!(&lines[6..], ["", "add new", "", "with a body"]);
    // By id too, and an unknown one is NotFound.
    let id = shown["changeset"].as_str().unwrap();
    assert_eq!(json(&["--server", &base, "show", id]), shown);
    let (error, object) = json_error(&["--server", &base, "show", &"0".repeat(64)]);
    assert_eq!(object["code"], "NotFound", "{error}");
}

#[test]
fn a_commit_with_no_context_records_none_and_a_refused_meta_commits_nothing() {
    let (base, one, _) = two_copies("meta-none");
    let dir = one.to_str().unwrap();
    std::fs::write(one.join("plain.txt"), b"p\n").unwrap();
    // Refused: the key is not the agent family. The working copy and the ref are untouched.
    let before = json(&["--server", &base, "log"]);
    let (error, object) = json_error(&[
        "commit",
        "-m",
        "m",
        "--dir",
        dir,
        "--meta",
        "git.commit=abc",
    ]);
    assert!(matches!(error, Error::BadMetadata { .. }), "{error}");
    assert_eq!(object["code"], "BadMetadata");
    assert_eq!(
        gw(&["status", "--dir", dir]),
        "A plain.txt\n",
        "still uncommitted"
    );
    assert_eq!(json(&["--server", &base, "log"]), before, "nothing landed");

    gw(&["commit", "-m", "plain", "--dir", dir]);
    let shown = json(&["--server", &base, "show", "main"]);
    assert_eq!(
        shown["metadata"],
        serde_json::json!({}),
        "opt-in: nothing recorded"
    );
}

#[test]
fn context_survives_a_rebase_onto_another_writers_commit() {
    let (base, one, two) = two_copies("meta-rebase");
    let dir = |path: &std::path::Path| path.to_str().unwrap().to_owned();
    std::fs::write(one.join("one.txt"), b"1\n").unwrap();
    std::fs::write(two.join("two.txt"), b"2\n").unwrap();
    gw(&["commit", "-m", "one", "--dir", &dir(&one)]);
    // The second commit lands rebased onto the first.
    let landed = json(&[
        "commit",
        "-m",
        "two",
        "--dir",
        &dir(&two),
        "--meta",
        "agent.session=s-42",
    ]);
    assert_ne!(landed["changeset"], landed["landed"], "it was rebased");
    let shown = json(&["--server", &base, "show", "main"]);
    assert_eq!(shown["metadata"]["agent.session"], "s-42");
    assert!(
        shown["metadata"]["rebased-from"].is_string(),
        "the server's own key is there too"
    );
}

#[test]
fn blame_prints_a_line_each_with_its_changeset_and_author_and_json_carries_the_agent_context() {
    let (base, one, _) = two_copies("blame");
    let dir = one.to_str().unwrap();
    std::fs::write(one.join("a.txt"), b"a\nsecond line\nthird line\n").unwrap();
    gw(&[
        "commit",
        "-m",
        "grow a",
        "--dir",
        dir,
        "--author",
        "ada",
        "--meta",
        "agent.model=claude-opus-5-5",
    ]);
    std::fs::write(one.join("a.txt"), b"a\nSECOND LINE\nthird line\n").unwrap();
    gw(&["commit", "-m", "shout", "--dir", dir, "--author", "bob"]);

    let text = gw(&["--server", &base, "blame", "a.txt"]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    // The first line predates both commits: it is the import's, written by the default author.
    assert!(
        lines[0].ends_with(&format!("{DEFAULT_AUTHOR} 1) a")),
        "{text}"
    );
    assert!(lines[1].contains(" bob 2) SECOND LINE"), "{text}");
    assert!(lines[2].contains(" ada 3) third line"), "{text}");
    for line in &lines {
        assert!(line.as_bytes()[8] == b' ', "an 8-digit id first: {line}");
    }

    let shown = json(&["--server", &base, "blame", "a.txt"]);
    assert_eq!(shown["path"], "a.txt");
    assert_eq!(shown["lines"], 3);
    let runs = shown["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[2]["author"], "ada");
    assert_eq!(
        runs[2]["metadata"]["agent.model"], "claude-opus-5-5",
        "the agent shows in the blame"
    );
    assert_eq!(runs[0]["metadata"], serde_json::json!({}));
    // At an older changeset, by id.
    let history = json(&["--server", &base, "log"]);
    let older = history["changesets"][1]["id"].as_str().unwrap().to_owned();
    let then = json(&["--server", &base, "blame", "a.txt", "--ref", &older]);
    assert_eq!(
        then["runs"].as_array().unwrap().len(),
        2,
        "the import's line, and the grow's two"
    );
    // A path that is not a file is an error naming it.
    let (_, object) = json_error(&["--server", &base, "blame", "nope.txt"]);
    assert_eq!(object["code"], "NotFound");
    let (_, bad) = json_error(&["--server", &base, "blame", "../x"]);
    assert_eq!(bad["code"], "InvalidPath");
}

#[test]
fn whoami_is_described_whatever_the_server_says() {
    use super::access::describe;
    use graftwood_core::{PrincipalInfo, WhoAmI};
    assert_eq!(
        describe(&WhoAmI::open()),
        "anyone: this server does not require a token; scopes read, write, land:*"
    );
    let limited = WhoAmI::new(
        Some(PrincipalInfo::new("ci-bot", "agent")),
        vec!["read".into(), "land:main".into()],
        vec!["services/api".into(), "docs".into()],
        Some(1_800_000_000_000),
    );
    assert_eq!(
        describe(&limited),
        "ci-bot (agent); scopes read, land:main; may create changesets under services/api, docs; expires at 1800000000000 ms since the epoch"
    );
}
