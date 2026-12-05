//! Tests for `gw git export`: how the command picks the branch and prefix,
//! creates a repository, refuses under `--strict`, and words its report.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use graftwood_core::{
    Change, CreateChangeset, EntryKind, FrameWriter, ObjectId, ObjectKind, RepoPath, UpdateRef,
    object_id,
};

use super::{DEFAULT_EMAIL_DOMAIN, GitExport, Mode, git_export, plural, report};
use crate::git::fixture::Fixture;
use crate::git::{ExportReason, ExportSummary};
use crate::test_support::{real_server, scratch};
use crate::{Error, ServerClient};

/// A ref `main` with one changeset that writes `files`.
fn served(files: &[(&str, &str)]) -> ServerClient {
    let client = ServerClient::new(real_server());
    let mut changes = Vec::new();
    for (path, text) in files {
        let blob = object_id(ObjectKind::Blob, text.as_bytes());
        let mut frames = FrameWriter::new();
        frames.push(blob, text.as_bytes());
        client.upload_blobs(&frames.finish()).unwrap();
        changes.push(Change::Upsert {
            path: RepoPath::new(*path).unwrap(),
            kind: EntryKind::File,
            blob,
        });
    }
    let request = CreateChangeset::new(Vec::new(), changes, "Ada <ada@example.com>", "one\n");
    let id = client.create_changeset(&request).unwrap().id;
    client.update_ref("main", UpdateRef::new(None, id)).unwrap();
    client
}

fn args(repo: &std::path::Path) -> GitExport<'_> {
    GitExport {
        repo,
        ref_name: "main",
        branch: None,
        paths: None,
        email_domain: DEFAULT_EMAIL_DOMAIN,
        init: false,
        strict: false,
        verify: false,
        mode: Mode::Write,
    }
}

fn summary() -> ExportSummary {
    let id: ObjectId = object_id(ObjectKind::Changeset, b"x");
    ExportSummary {
        ref_tip: id,
        changesets: 3,
        built: 2,
        reused: 1,
        unchanged: 0,
        skips: Vec::new(),
        branch_tip: Some("abc".to_owned()),
        recomputed: false,
        dry_run: false,
    }
}

#[test]
fn the_branch_defaults_to_graftwood_slash_the_ref() {
    let client = served(&[("a", "a")]);
    let repo = Fixture::new("export-cmd-default");
    let (branch, done) = git_export(&client, &args(repo.dir())).unwrap();
    assert_eq!(branch, "graftwood/main");
    assert_eq!(done.built, 1);
    assert_eq!(
        repo.git(&["rev-parse", "refs/heads/graftwood/main"]).len(),
        40
    );
}

#[test]
fn a_named_branch_and_a_prefix_are_used() {
    let client = served(&[("src/a", "a"), ("docs/d", "d")]);
    let repo = Fixture::new("export-cmd-named");
    let named = GitExport {
        branch: Some("mirror"),
        email_domain: "example.org",
        ..args(repo.dir())
    };
    let (branch, _) = git_export(&client, &named).unwrap();
    assert_eq!(branch, "mirror");

    let prefixed = GitExport {
        paths: Some("/src/"),
        ..args(repo.dir())
    };
    let (branch, done) = git_export(&client, &prefixed).unwrap();
    assert_eq!(
        branch, "graftwood/main/src",
        "slashes around it are trimmed"
    );
    assert_eq!(done.built, 1);
    let tip = repo.git(&["rev-parse", &format!("refs/heads/{branch}")]);
    assert_eq!(repo.git(&["ls-tree", "-r", "--name-only", &tip]), "a");
}

#[test]
fn a_bad_prefix_is_an_error_before_anything_is_written() {
    let client = served(&[("a", "a")]);
    let repo = Fixture::new("export-cmd-bad-prefix");
    let bad = GitExport {
        paths: Some("a/../b"),
        ..args(repo.dir())
    };
    assert!(git_export(&client, &bad).is_err());
    assert_eq!(repo.git(&["for-each-ref"]), "");
}

#[test]
fn init_creates_a_bare_repository_and_only_when_asked() {
    let client = served(&[("a", "a")]);
    let dir = scratch("export-cmd-init").join("new.git");
    let without = git_export(&client, &args(&dir));
    assert!(matches!(without, Err(Error::GitFailed { .. })));
    assert!(!dir.exists());

    let dry = GitExport {
        init: true,
        mode: Mode::DryRun,
        ..args(&dir)
    };
    assert!(git_export(&client, &dry).is_err());
    assert!(!dir.exists(), "a dry run creates nothing");

    let with = GitExport {
        init: true,
        ..args(&dir)
    };
    let (_, done) = git_export(&client, &with).unwrap();
    assert_eq!(done.built, 1);
    assert!(dir.join("HEAD").exists(), "a bare repository");

    // Running again with --init on what exists is fine.
    let (_, again) = git_export(&client, &with).unwrap();
    assert_eq!(again.changesets, 0);
}

#[test]
fn init_on_a_directory_that_is_not_a_repository_fails() {
    let client = served(&[("a", "a")]);
    let dir = scratch("export-cmd-not-a-repo");
    let with = GitExport {
        init: true,
        ..args(&dir)
    };
    let error = git_export(&client, &with).unwrap_err();
    assert!(matches!(error, Error::GitFailed { .. }), "{error}");
}

#[test]
fn init_that_git_refuses_is_an_error() {
    let client = served(&[("a", "a")]);
    let blocker = scratch("export-cmd-init-blocked").join("file");
    std::fs::write(&blocker, b"in the way").unwrap();
    let inside = blocker.join("repo");
    let with = GitExport {
        init: true,
        ..args(&inside)
    };
    assert!(matches!(
        git_export(&client, &with),
        Err(Error::GitFailed { .. })
    ));
}

#[test]
fn strict_refuses_a_git_directory_before_writing() {
    let client = served(&[("ok", "ok"), (".git/config", "evil")]);
    let repo = Fixture::new("export-cmd-strict");
    let strict = GitExport {
        strict: true,
        ..args(repo.dir())
    };
    let error = git_export(&client, &strict).unwrap_err();
    assert!(matches!(error, Error::SkipsRefused { count: 1 }), "{error}");
    assert_eq!(repo.git(&["for-each-ref"]), "");
}

#[test]
fn the_report_says_what_was_exported() {
    assert_eq!(
        report(&summary(), "main", "graftwood/main"),
        "exported 3 changesets: 2 built, 1 reused to graftwood/main, now at abc\n"
    );
    let dry = ExportSummary {
        dry_run: true,
        ..summary()
    };
    assert_eq!(
        report(&dry, "main", "b"),
        "would export 3 changesets: 2 built, 1 reused to b\n"
    );
}

#[test]
fn the_report_says_when_there_is_nothing_to_do() {
    let none = ExportSummary {
        changesets: 0,
        built: 0,
        reused: 0,
        ..summary()
    };
    assert_eq!(
        report(&none, "main", "b"),
        "b is up to date with main at abc\n"
    );
    let missing = ExportSummary {
        branch_tip: None,
        ..none
    };
    assert_eq!(report(&missing, "main", "b"), "b is up to date with main\n");
}

#[test]
fn the_report_mentions_a_rebuild_unchanged_changesets_and_skips() {
    use crate::git::export_skip;
    let full = ExportSummary {
        recomputed: true,
        unchanged: 1,
        skips: vec![
            export_skip(".git/a", ExportReason::GitDirectory),
            export_skip(".git/b", ExportReason::GitDirectory),
            export_skip(".git/c", ExportReason::GitDirectory),
            export_skip(".git/d", ExportReason::GitDirectory),
            export_skip("m/.gitmodules", ExportReason::GitmodulesSymlink),
        ],
        ..summary()
    };
    let text = report(&full, "main", "b");
    assert!(
        text.contains("history was rebuilt from the root\n"),
        "{text}"
    );
    assert!(
        text.contains("1 changeset left the exported directory alone and made no commit\n"),
        "{text}"
    );
    assert!(text.contains("skipped 5 paths:\n"), "{text}");
    assert!(
        text.contains("  path with a .git component: 4 (.git/a, .git/b, .git/c, and more)\n"),
        "{text}"
    );
    assert!(
        text.contains("  .gitmodules symlink: 1 (m/.gitmodules)\n"),
        "{text}"
    );
}

#[test]
fn plurals_read_naturally() {
    assert_eq!(plural(1, "path"), "1 path");
    assert_eq!(plural(2, "path"), "2 paths");
}
