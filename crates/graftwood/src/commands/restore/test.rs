//! Tests for `gw restore`: what it puts back, what it leaves alone, and what it refuses.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};

use super::{Restored, restore};
use crate::commands::{clone, import, status};
use crate::test_support::{real_server, scratch, unreachable_server};
use crate::{Error, Link, ServerClient};

/// A working copy cloned from a repository of a few files, one executable.
fn working_copy(name: &str) -> (ServerClient, PathBuf) {
    let client = ServerClient::new(real_server());
    let source = scratch(&format!("{name}-source"));
    for (path, body) in [
        ("README.md", "# demo\n"),
        ("src/lib.rs", "pub fn f() {}\n"),
        ("src/bin/main.rs", "fn main() {}\n"),
        ("docs/guide.md", "guide\n"),
        ("src.txt", "a sibling whose name starts like src\n"),
    ] {
        let full = source.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, body).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::write(source.join("run.sh"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(source.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    }
    import(&client, &source, "main", "test", "import").unwrap();
    let root = scratch(&format!("{name}-copy"));
    clone(&client, "main", &root, None).unwrap();
    (client, root)
}

fn marks(root: &Path) -> Vec<String> {
    status(&Link::direct(), root)
        .unwrap()
        .marks
        .into_iter()
        .map(|(mark, path)| format!("{} {path}", mark.letter()))
        .collect()
}

fn paths(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn a_changed_a_deleted_and_an_added_file_are_put_back_and_status_is_clean() {
    let (_, root) = working_copy("restore-each");
    fs::write(root.join("README.md"), "# mine\n").unwrap();
    fs::remove_file(root.join("docs/guide.md")).unwrap();
    fs::write(root.join("new.txt"), "new\n").unwrap();
    assert_eq!(
        marks(&root),
        ["M README.md", "D docs/guide.md", "A new.txt"]
    );

    let done = restore(
        &Link::direct(),
        &root,
        &paths(&["README.md", "docs/guide.md", "new.txt"]),
    )
    .unwrap();
    assert_eq!(
        done,
        [
            Restored::File("README.md".to_owned()),
            Restored::File("docs/guide.md".to_owned()),
            Restored::Removed("new.txt".to_owned()),
        ]
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "# demo\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("docs/guide.md")).unwrap(),
        "guide\n"
    );
    assert!(!root.join("new.txt").exists());
    assert_eq!(marks(&root), Vec::<String>::new());
}

#[test]
fn a_directory_restores_everything_under_it_and_nothing_outside() {
    let (_, root) = working_copy("restore-dir");
    fs::write(root.join("src/lib.rs"), "changed\n").unwrap();
    fs::write(root.join("src/bin/main.rs"), "changed\n").unwrap();
    fs::write(root.join("src/extra.rs"), "extra\n").unwrap();
    fs::write(root.join("README.md"), "# mine\n").unwrap();
    fs::write(root.join("src.txt"), "mine\n").unwrap();
    let done = restore(&Link::direct(), &root, &paths(&["src"])).unwrap();
    assert_eq!(
        done,
        [
            Restored::File("src/bin/main.rs".to_owned()),
            Restored::Removed("src/extra.rs".to_owned()),
            Restored::File("src/lib.rs".to_owned()),
        ]
    );
    assert_eq!(
        marks(&root),
        ["M README.md", "M src.txt"],
        "a path that was not named keeps its change, even one whose name starts the same"
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "# mine\n"
    );
}

#[test]
fn an_unchanged_file_prints_nothing_and_a_path_that_matches_nothing_writes_nothing() {
    let (_, root) = working_copy("restore-none");
    assert_eq!(
        restore(&Link::direct(), &root, &paths(&["README.md"])).unwrap(),
        []
    );
    fs::write(root.join("README.md"), "# mine\n").unwrap();
    // One good path and one that names nothing: the whole call is refused, the good one too.
    let error = restore(&Link::direct(), &root, &paths(&["README.md", "no/such"])).unwrap_err();
    assert!(
        matches!(&error, Error::NothingToRestore { path } if path == "no/such"),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "# mine\n"
    );
    assert_eq!(
        error.to_string(),
        "nothing to restore at no/such: it is not tracked and not a local file"
    );
}

#[test]
fn the_state_directory_and_paths_that_leave_the_working_copy_are_refused() {
    let (_, root) = working_copy("restore-unsafe");
    let before = fs::read(root.join(".gw/state")).unwrap();
    for bad in [".gw/state", ".GW", ".gw"] {
        let error = restore(&Link::direct(), &root, &paths(&[bad])).unwrap_err();
        assert!(matches!(error, Error::UnsafePath { .. }), "{bad}: {error}");
    }
    for bad in ["../outside", "/etc/passwd", "a//b"] {
        let error = restore(&Link::direct(), &root, &paths(&[bad])).unwrap_err();
        assert!(matches!(error, Error::Engine(_)), "{bad}: {error}");
    }
    assert_eq!(fs::read(root.join(".gw/state")).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn an_executables_mode_comes_back_with_its_content() {
    use std::os::unix::fs::PermissionsExt;
    let (_, root) = working_copy("restore-mode");
    fs::remove_file(root.join("run.sh")).unwrap();
    fs::write(root.join("run.sh"), "not a script\n").unwrap();
    restore(&Link::direct(), &root, &paths(&["run.sh"])).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("run.sh")).unwrap(),
        "#!/bin/sh\n"
    );
    let mode = fs::metadata(root.join("run.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111, "executable again");
    assert_eq!(marks(&root), Vec::<String>::new());
}

#[test]
fn an_unreachable_server_leaves_every_file_as_it_was() {
    let (_, root) = working_copy("restore-down");
    fs::write(root.join("README.md"), "# mine\n").unwrap();
    fs::write(root.join("new.txt"), "new\n").unwrap();
    // Point the working copy at a server that is not there.
    crate::remote::write(
        &crate::remote::working_copy_config(&root),
        &unreachable_server(),
    )
    .unwrap();
    let state = fs::read(root.join(".gw/state")).unwrap();
    let error = restore(&Link::direct(), &root, &paths(&["README.md", "new.txt"])).unwrap_err();
    assert!(
        !matches!(
            error,
            Error::NothingToRestore { .. } | Error::UnsafePath { .. }
        ),
        "{error}"
    );
    assert_eq!(
        fs::read_to_string(root.join("README.md")).unwrap(),
        "# mine\n"
    );
    assert!(
        root.join("new.txt").exists(),
        "even the file it would have removed"
    );
    assert_eq!(fs::read(root.join(".gw/state")).unwrap(), state);
}

#[test]
fn a_dropped_change_to_one_path_leaves_the_others_edits_to_commit() {
    let (client, root) = working_copy("restore-commit");
    fs::write(root.join("README.md"), "# mine\n").unwrap();
    fs::write(root.join("docs/guide.md"), "my guide\n").unwrap();
    restore(&Link::direct(), &root, &paths(&["README.md"])).unwrap();
    crate::commands::commit(&Link::direct(), &root, "t", "keeps the other edit").unwrap();
    let fresh = scratch("restore-commit-fresh");
    clone(&client, "main", &fresh, None).unwrap();
    assert_eq!(
        fs::read_to_string(fresh.join("docs/guide.md")).unwrap(),
        "my guide\n"
    );
    assert_eq!(
        fs::read_to_string(fresh.join("README.md")).unwrap(),
        "# demo\n"
    );
}
