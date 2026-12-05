//! Tests for planning one changeset's commit, with no repository: what the
//! repository holds is a closure the test supplies.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use graftwood_core::{
    Change, Changeset, CreateChangeset, EntryKind, ObjectId, ObjectKind, RepoPath, object_id,
};

use super::{Build, Known, Options, Planned, Reason, Step, plan, snapshot_steps};

fn blob(text: &str) -> ObjectId {
    object_id(ObjectKind::Blob, text.as_bytes())
}

fn path(text: &str) -> RepoPath {
    RepoPath::new(text).unwrap()
}

fn upsert(text: &str, kind: EntryKind, content: &str) -> Change {
    Change::Upsert {
        path: path(text),
        kind,
        blob: blob(content),
    }
}

fn delete(text: &str) -> Change {
    Change::Delete { path: path(text) }
}

fn set(mode: &'static str, text: &str, content: &str) -> Step {
    Step::Set {
        mode,
        blob: blob(content),
        path: text.to_owned(),
    }
}

/// A changeset with the given changes, parents, and metadata.
fn changeset(changes: Vec<Change>, parents: usize, metadata: &[(&str, &str)]) -> Changeset {
    let parents = (0..parents)
        .map(|n| object_id(ObjectKind::Changeset, &[u8::try_from(n).unwrap()]))
        .collect();
    let mut request = CreateChangeset::new(parents, changes, "Ada <ada@example.com>", "message\n");
    for (key, value) in metadata {
        request
            .metadata
            .insert((*key).to_owned(), (*value).to_owned());
    }
    Changeset::from_request(request, 1_700_000_000_000)
}

fn options() -> Options {
    Options {
        domain: "graftwood.invalid".to_owned(),
        prefix: None,
    }
}

fn with_prefix(prefix: &str) -> Options {
    Options {
        prefix: Some(path(prefix)),
        ..options()
    }
}

/// Plans with a repository holding exactly the commits in `held`.
fn planned(changeset: &Changeset, options: &Options, held: &[&str]) -> Planned {
    planned_with(changeset, options, held, &[])
}

fn planned_with(
    changeset: &Changeset,
    options: &Options,
    held: &[&str],
    extra_parents: &[Option<String>],
) -> Planned {
    planned_fitting(changeset, options, held, extra_parents, true)
}

fn planned_fitting(
    changeset: &Changeset,
    options: &Options,
    held: &[&str],
    extra_parents: &[Option<String>],
    fits: bool,
) -> Planned {
    let held = |id: &str| held.contains(&id);
    let fits = |_: &str| fits;
    plan(
        changeset,
        options,
        &Known {
            held: &held,
            fits: &fits,
            extra_parents,
        },
    )
}

fn built(planned: Planned) -> Build {
    match planned {
        Planned::Build(build) => *build,
        other => panic!("expected a new commit, got {other:?}"),
    }
}

#[test]
fn an_unrebased_imported_changeset_reuses_its_commit() {
    let imported = changeset(vec![], 1, &[("git.commit", "abc123")]);
    assert_eq!(
        planned(&imported, &options(), &["abc123"]),
        Planned::Reuse("abc123".to_owned())
    );
}

#[test]
fn a_held_commit_that_does_not_follow_the_previous_one_is_rebuilt_and_says_so() {
    let imported = changeset(vec![], 1, &[("git.commit", "abc123")]);
    let build = built(planned_fitting(
        &imported,
        &options(),
        &["abc123"],
        &[],
        false,
    ));
    assert_eq!(
        build.extra["export.reuse-refused"],
        "its first parent is not the previous exported commit"
    );
    let absent = built(planned_fitting(&imported, &options(), &[], &[], false));
    assert!(!absent.extra.contains_key("export.reuse-refused"));
}

#[test]
fn a_commit_the_repository_lacks_is_built_and_keeps_its_idents() {
    let author = "Ada Author <ada@example.com> 1700000000 -0330";
    let imported = changeset(
        vec![upsert("a", EntryKind::File, "a")],
        1,
        &[("git.commit", "abc123"), ("git.author", author)],
    );
    let build = built(planned(&imported, &options(), &[]));
    assert_eq!(build.idents.author, author);
    assert_eq!(build.steps, vec![set("100644", "a", "a")]);
    assert_eq!(build.message, "message\n");
}

#[test]
fn a_rebased_changeset_is_built_even_when_its_commit_exists() {
    let rebased = changeset(
        vec![],
        1,
        &[("git.commit", "abc123"), ("rebased-from", "deadbeef")],
    );
    assert!(matches!(
        planned(&rebased, &options(), &["abc123"]),
        Planned::Build(_)
    ));
}

#[test]
fn an_exported_prefix_never_reuses_a_commit() {
    let imported = changeset(
        vec![upsert("src/a", EntryKind::File, "a")],
        1,
        &[("git.commit", "abc123")],
    );
    let build = built(planned(&imported, &with_prefix("src"), &["abc123"]));
    assert_eq!(build.steps, vec![set("100644", "a", "a")]);
}

#[test]
fn modes_follow_the_entry_kind() {
    let all = changeset(
        vec![
            upsert("f", EntryKind::File, "f"),
            upsert("x", EntryKind::Executable, "x"),
            upsert("l", EntryKind::Symlink, "l"),
            upsert("t", EntryKind::Tree, "t"),
        ],
        1,
        &[],
    );
    let steps = built(planned(&all, &options(), &[])).steps;
    assert_eq!(
        steps,
        vec![
            set("100644", "f", "f"),
            set("120000", "l", "l"),
            set("100755", "x", "x"),
        ],
        "sorted by path, and a tree is not a file"
    );
}

#[test]
fn deletes_come_before_sets_so_a_file_can_become_a_directory() {
    let swap = changeset(
        vec![
            delete("a"),
            upsert("a/b", EntryKind::File, "b"),
            delete("z/old"),
        ],
        1,
        &[],
    );
    let steps = built(planned(&swap, &options(), &[])).steps;
    assert_eq!(
        steps,
        vec![
            Step::Delete("a".to_owned()),
            Step::Delete("z/old".to_owned()),
            set("100644", "a/b", "b"),
        ]
    );
}

#[test]
fn a_changeset_with_no_changes_is_an_empty_commit() {
    let empty = changeset(vec![], 1, &[]);
    let build = built(planned(&empty, &options(), &[]));
    assert_eq!(build.steps, Vec::<Step>::new());
    assert!(build.extra.is_empty());
}

#[test]
fn git_directories_in_any_letter_case_are_skipped_and_reported() {
    let bad = changeset(
        vec![
            upsert(".git/config", EntryKind::File, "c"),
            upsert("sub/.GIT/hooks/x", EntryKind::Executable, "x"),
            upsert(".gitignore", EntryKind::File, "i"),
            delete(".git/old"),
        ],
        1,
        &[],
    );
    let build = built(planned(&bad, &options(), &[]));
    assert_eq!(build.steps, vec![set("100644", ".gitignore", "i")]);
    assert_eq!(build.skips.len(), 2);
    assert!(
        build
            .skips
            .iter()
            .all(|skip| skip.reason == Reason::GitDirectory)
    );
    assert_eq!(
        build.extra["export.skipped"],
        "2 skipped: path with a .git component: .git/config; path with a .git component: sub/.GIT/hooks/x"
    );
}

#[test]
fn only_a_gitmodules_symlink_is_skipped() {
    let changes = changeset(
        vec![
            upsert(".gitmodules", EntryKind::File, "ok"),
            upsert("a/.GitModules", EntryKind::Symlink, "../x"),
        ],
        1,
        &[],
    );
    let build = built(planned(&changes, &options(), &[]));
    assert_eq!(build.steps, vec![set("100644", ".gitmodules", "ok")]);
    assert_eq!(build.skips[0].reason, Reason::GitmodulesSymlink);
}

#[test]
fn a_long_skip_list_is_cut_short() {
    let many = changeset(
        (0..8)
            .map(|n| upsert(&format!(".git/{n}"), EntryKind::File, "x"))
            .collect(),
        1,
        &[],
    );
    let note = built(planned(&many, &options(), &[])).extra["export.skipped"].clone();
    assert!(note.starts_with("8 skipped: "), "{note}");
    assert!(note.ends_with("; and 3 more"), "{note}");
}

#[test]
fn a_prefix_exports_its_subtree_with_paths_from_its_root() {
    let changes = changeset(
        vec![
            upsert("src/a", EntryKind::File, "a"),
            upsert("srcs/b", EntryKind::File, "b"),
            upsert("docs/c", EntryKind::File, "c"),
            delete("src/old"),
        ],
        1,
        &[],
    );
    let build = built(planned(&changes, &with_prefix("src"), &[]));
    assert_eq!(
        build.steps,
        vec![Step::Delete("old".to_owned()), set("100644", "a", "a")]
    );
}

#[test]
fn a_changeset_outside_the_prefix_makes_no_commit() {
    let outside = changeset(vec![upsert("docs/c", EntryKind::File, "c")], 1, &[]);
    assert_eq!(
        planned(&outside, &with_prefix("src"), &[]),
        Planned::Nothing
    );
    let empty = changeset(vec![], 1, &[]);
    assert_eq!(planned(&empty, &with_prefix("src"), &[]), Planned::Nothing);
}

#[test]
fn deleting_the_prefix_empties_the_tree_and_a_file_there_is_skipped() {
    let gone = changeset(vec![delete("src")], 1, &[]);
    assert_eq!(
        built(planned(&gone, &with_prefix("src"), &[])).steps,
        vec![Step::DeleteAll]
    );
    let file = changeset(vec![upsert("src", EntryKind::File, "f")], 1, &[]);
    let build = built(planned(&file, &with_prefix("src"), &[]));
    assert_eq!(build.steps, vec![Step::DeleteAll]);
    assert_eq!(build.skips[0].reason, Reason::PrefixIsFile);
    assert_eq!(build.skips[0].reason.name(), "file at the exported prefix");
}

#[test]
fn recorded_merged_parents_are_kept_only_when_every_one_is_held() {
    let merge = changeset(vec![], 1, &[("git.merged-parents", "aaa,bbb")]);
    assert_eq!(
        built(planned(&merge, &options(), &["aaa", "bbb"])).merged,
        ["aaa", "bbb"]
    );
    assert_eq!(
        built(planned(&merge, &options(), &["aaa"])).merged,
        Vec::<String>::new()
    );
    assert!(built(planned(&merge, &options(), &[])).extra.is_empty());
}

#[test]
fn real_second_parents_are_mapped_and_unmapped_ones_are_counted() {
    let merge = changeset(vec![], 4, &[]);
    let extra = [Some("aaa".to_owned()), None, Some("ccc".to_owned())];
    let build = built(planned_with(&merge, &options(), &[], &extra));
    assert_eq!(build.merged, ["aaa", "ccc"]);
    assert_eq!(build.extra["export.dropped-parents"], "1");
    let all = [
        Some("aaa".to_owned()),
        Some("bbb".to_owned()),
        Some("ccc".to_owned()),
    ];
    let build = built(planned_with(&merge, &options(), &[], &all));
    assert!(!build.extra.contains_key("export.dropped-parents"));
}

#[test]
fn the_encoding_header_comes_back() {
    let latin = changeset(vec![], 1, &[("git.encoding", "ISO-8859-1")]);
    assert_eq!(
        built(planned(&latin, &options(), &[])).encoding.as_deref(),
        Some("ISO-8859-1")
    );
    assert_eq!(
        built(planned(&changeset(vec![], 1, &[]), &options(), &[])).encoding,
        None
    );
}

#[test]
fn a_snapshot_is_rebuilt_from_nothing() {
    let files = vec![
        (path("src/a"), EntryKind::File, blob("a")),
        (path(".git/x"), EntryKind::File, blob("x")),
        (path("run"), EntryKind::Executable, blob("r")),
        (path("docs/readme"), EntryKind::File, blob("d")),
    ];
    let (steps, skips) = snapshot_steps(&files, &options());
    assert_eq!(
        steps,
        vec![
            Step::DeleteAll,
            set("100644", "src/a", "a"),
            set("100755", "run", "r"),
            set("100644", "docs/readme", "d"),
        ]
    );
    assert_eq!(skips.len(), 1);
    let (steps, _) = snapshot_steps(&files, &with_prefix("src"));
    assert_eq!(steps, vec![Step::DeleteAll, set("100644", "a", "a")]);
}
