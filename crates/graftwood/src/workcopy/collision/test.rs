//! Unit tests for finding paths a case-ignoring filesystem cannot keep apart.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;

use super::{Forced, check, check_folded, find, ignores_case};
use crate::Error;
use crate::test_support::scratch;

fn clash<'a>(existing: &[&'a str], incoming: &[&'a str]) -> Option<(String, String)> {
    find(existing.iter().copied(), incoming.iter().copied())
}

fn pair(first: &str, second: &str) -> (String, String) {
    (first.to_owned(), second.to_owned())
}

#[test]
fn two_spellings_of_a_file_collide_and_the_earlier_path_comes_first() {
    assert_eq!(
        clash(&[], &["Upper.txt", "upper.txt"]),
        Some(pair("Upper.txt", "upper.txt"))
    );
    assert_eq!(
        clash(&[], &["upper.txt", "Upper.txt"]),
        Some(pair("upper.txt", "Upper.txt"))
    );
    assert_eq!(
        clash(&["README.md"], &["readme.md"]),
        Some(pair("README.md", "readme.md"))
    );
}

#[test]
fn two_spellings_of_a_directory_collide_even_when_the_files_differ() {
    assert_eq!(
        clash(&[], &["DIR/y", "dir/x"]),
        Some(pair("DIR/y", "dir/x"))
    );
    assert_eq!(
        clash(&[], &["a/B/c", "a/b/d"]),
        Some(pair("a/B/c", "a/b/d"))
    );
    assert_eq!(
        clash(&["src/Lib/a.rs"], &["src/lib/b.rs"]),
        Some(pair("src/Lib/a.rs", "src/lib/b.rs"))
    );
}

#[test]
fn a_file_and_a_directory_that_differ_in_case_collide() {
    assert_eq!(
        clash(&[], &["Docs", "docs/guide.md"]),
        Some(pair("Docs", "docs/guide.md"))
    );
}

#[test]
fn capitals_outside_ascii_are_folded_too() {
    assert_eq!(
        clash(&[], &["\u{c9}t\u{e9}", "\u{e9}t\u{e9}"]),
        Some(pair("\u{c9}t\u{e9}", "\u{e9}t\u{e9}"))
    );
}

#[test]
fn paths_that_differ_in_more_than_case_do_not_collide() {
    assert_eq!(
        clash(&[], &["a/b", "a/c", "ab", "A2/b", "a/b2", "a/b/c"]),
        None
    );
    assert_eq!(clash(&[], &[]), None);
    assert_eq!(clash(&["x"], &[]), None);
}

#[test]
fn a_path_spelled_the_same_as_an_existing_one_is_not_a_collision() {
    assert_eq!(
        clash(&["Upper.txt", "dir/x"], &["Upper.txt", "dir/y"]),
        None
    );
}

#[test]
fn spellings_that_are_both_already_there_are_not_this_checkouts_to_report() {
    // A working copy that already holds both spellings is broken, but an
    // update that adds an unrelated file is not what broke it.
    assert_eq!(clash(&["Upper.txt", "upper.txt"], &["other.txt"]), None);
    assert_eq!(
        clash(&["Upper.txt", "upper.txt"], &["UPPER.txt"]),
        Some(pair("Upper.txt", "UPPER.txt"))
    );
}

#[test]
fn the_error_names_both_paths() {
    let error = check_folded(["README.md"], ["readme.md"]).unwrap_err();
    assert!(matches!(
        &error,
        Error::PathCollision { first, second } if first == "README.md" && second == "readme.md"
    ));
    let message = error.to_string();
    assert!(
        message.contains("README.md") && message.contains("readme.md"),
        "{message}"
    );
    assert!(check_folded(["a"], ["b"]).is_ok());
}

#[test]
fn a_filesystem_that_tells_case_apart_is_not_checked() {
    let root = scratch("collision-sensitive");
    // Whatever this disk does, a probe that finds it case sensitive passes
    // colliding names, and one that finds it case-ignoring refuses them.
    let colliding = ["Upper.txt", "upper.txt"];
    if !ignores_case(&root) {
        assert!(check(&root, [], colliding).is_ok());
    }
    let _forced = Forced::ignoring_case();
    assert!(matches!(
        check(&root, [], colliding),
        Err(Error::PathCollision { .. })
    ));
    // Nothing incoming, nothing to refuse.
    assert!(check(&root, colliding, []).is_ok());
}

#[test]
fn the_probe_agrees_with_what_the_filesystem_does_and_leaves_nothing_behind() {
    let root = scratch("collision-probe");
    fs::write(root.join("probe-file"), b"x").unwrap();
    let observed = root.join("PROBE-FILE").exists();
    assert_eq!(ignores_case(&root), observed);
    let names: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["probe-file"]);
    // A directory that is not there cannot be probed, and is not checked.
    assert!(!ignores_case(&root.join("missing")));
}
