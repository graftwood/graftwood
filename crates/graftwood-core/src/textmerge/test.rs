//! Tests for the text merge: fixed cases for each rule in the spec, and random edits checked against
//! a model that applies them by construction.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{MAX_BYTES, MAX_LINES, merge};
use crate::testing::simulation::Rng;

fn text(lines: &[&str]) -> Vec<u8> {
    lines
        .iter()
        .fold(String::new(), |mut out, line| {
            out.push_str(line);
            out.push('\n');
            out
        })
        .into_bytes()
}

fn merged(base: &[&str], ours: &[&str], theirs: &[&str]) -> Option<Vec<u8>> {
    merge(&text(base), &text(ours), &text(theirs))
}

const BASE: [&str; 6] = ["a", "b", "c", "d", "e", "f"];

#[test]
fn edits_to_distant_lines_both_land() {
    let got = merged(
        &BASE,
        &["A", "b", "c", "d", "e", "f"],
        &BASE_WITH_LAST_CHANGED,
    )
    .unwrap();
    assert_eq!(got, text(&["A", "b", "c", "d", "e", "F"]));
}

const BASE_WITH_LAST_CHANGED: [&str; 6] = ["a", "b", "c", "d", "e", "F"];

#[test]
fn an_insertion_and_a_deletion_apart_both_land() {
    let ours = ["a", "b", "new", "c", "d", "e", "f"];
    let theirs = ["a", "b", "c", "d", "f"];
    assert_eq!(
        merged(&BASE, &ours, &theirs).unwrap(),
        text(&["a", "b", "new", "c", "d", "f"])
    );
}

#[test]
fn overlapping_adjacent_and_same_point_edits_conflict() {
    // The same line, differently.
    assert!(
        merged(
            &BASE,
            &["a", "X", "c", "d", "e", "f"],
            &["a", "Y", "c", "d", "e", "f"]
        )
        .is_none()
    );
    // Neighbouring lines: adjacent hunks conflict, as in git.
    assert!(
        merged(
            &BASE,
            &["a", "X", "c", "d", "e", "f"],
            &["a", "b", "Y", "d", "e", "f"]
        )
        .is_none()
    );
    // Two different insertions at one point: the order is not ours to choose.
    assert!(
        merged(
            &BASE,
            &["a", "x", "b", "c", "d", "e", "f"],
            &["a", "y", "b", "c", "d", "e", "f"]
        )
        .is_none()
    );
    // An insertion next to a changed line.
    assert!(
        merged(
            &BASE,
            &["a", "b", "x", "c", "d", "e", "f"],
            &["a", "b", "C", "d", "e", "f"]
        )
        .is_none()
    );
    // A delete against an edit of the same line.
    assert!(
        merged(
            &BASE,
            &["a", "c", "d", "e", "f"],
            &["a", "B", "c", "d", "e", "f"]
        )
        .is_none()
    );
}

#[test]
fn a_line_apart_is_enough_to_merge() {
    let got = merged(
        &BASE,
        &["a", "X", "c", "d", "e", "f"],
        &["a", "b", "c", "Y", "e", "f"],
    )
    .unwrap();
    assert_eq!(got, text(&["a", "X", "c", "Y", "e", "f"]));
}

#[test]
fn the_same_edit_on_both_sides_is_taken_once() {
    let same = ["a", "X", "c", "d", "e", "f"];
    assert_eq!(merged(&BASE, &same, &same).unwrap(), text(&same));
    let same_insert = ["a", "b", "new", "c", "d", "e", "f"];
    assert_eq!(
        merged(&BASE, &same_insert, &same_insert).unwrap(),
        text(&same_insert)
    );
    // And alongside a different edit elsewhere.
    let theirs = ["a", "X", "c", "d", "e", "F"];
    assert_eq!(
        merged(&BASE, &same, &theirs).unwrap(),
        text(&["a", "X", "c", "d", "e", "F"])
    );
}

#[test]
fn one_side_unchanged_gives_the_other() {
    let changed = ["a", "X", "c", "d", "e", "f", "g"];
    assert_eq!(merged(&BASE, &BASE, &changed).unwrap(), text(&changed));
    assert_eq!(merged(&BASE, &changed, &BASE).unwrap(), text(&changed));
    assert_eq!(merge(b"", b"new\n", b"").unwrap(), b"new\n");
    assert_eq!(merge(b"", b"", b"").unwrap(), b"");
}

#[test]
fn a_final_line_without_a_newline_is_a_line_of_its_own() {
    // One side appends a line, the other leaves the end alone: the last line gains a newline for it.
    let got = merge(b"a\nb", b"A\nb", b"a\nb").unwrap();
    assert_eq!(got, b"A\nb");
    // Adding the final newline is an edit to that line, so a change to it on the other side conflicts.
    assert!(merge(b"a\nb", b"a\nb\n", b"a\nB").is_none());
    // And on a different line it merges.
    assert_eq!(
        merge(b"a\nb\nc", b"A\nb\nc", b"a\nb\nC").unwrap(),
        b"A\nb\nC"
    );
}

#[test]
fn a_file_that_is_not_text_or_is_too_big_does_not_merge() {
    assert!(merge(b"a\n", b"a\0\n", b"a\n").is_none());
    assert!(merge(b"a\n", b"a\n", b"\xff\xfe\n").is_none());
    // A big file on one side only would merge as that side's, were it not over the bound.
    let big = vec![b'x'; MAX_BYTES + 1];
    assert!(merge(b"a\n", b"a\n", &big).is_none());
    assert!(merge(b"a\n", &big, b"a\n").is_none());
    assert!(merge(&big, b"a\n", &big).is_none());
    let many = "\n".repeat(MAX_LINES + 1).into_bytes();
    assert!(merge(&many, b"x\n", &many).is_none());
    // Exactly at the bounds is still merged.
    let at_limit = "\n".repeat(MAX_LINES).into_bytes();
    assert_eq!(merge(&at_limit, &at_limit, &at_limit).unwrap(), at_limit);
}

/// A random base of unique lines, and a set of edits to it that do not touch, split between the two
/// sides, applied to a model.
fn disjoint_edits(seed: u64) -> (Vec<String>, Vec<String>, Vec<String>, Vec<String>) {
    let mut rng = Rng::new(seed);
    let base: Vec<String> = (0..20 + rng.below(20))
        .map(|n| format!("base {n}"))
        .collect();
    let mut ours = base.clone();
    let mut theirs = base.clone();
    let mut expected = base.clone();
    // Walk from the end so earlier indices stay valid; leave a line between edits.
    let mut at = base.len();
    let mut counter = 0;
    while let Some(next) = at.checked_sub(2 + rng.below(3)) {
        at = next;
        counter += 1;
        let mine = rng.below(2) == 0;
        let target = if mine { &mut ours } else { &mut theirs };
        match rng.below(3) {
            0 => {
                target[at] = format!("edit {counter}");
                expected[at] = format!("edit {counter}");
            }
            1 => {
                target.insert(at, format!("new {counter}"));
                expected.insert(at, format!("new {counter}"));
            }
            _ => {
                target.remove(at);
                expected.remove(at);
            }
        }
        // Skip a line so the next edit does not touch.
        at = at.saturating_sub(1);
    }
    (base, ours, theirs, expected)
}

#[test]
fn random_disjoint_edits_merge_to_the_model_and_the_sides_are_symmetric() {
    for seed in 0..300 {
        let (base, ours, theirs, expected) = disjoint_edits(seed);
        let join = |lines: &[String]| {
            lines.iter().fold(Vec::new(), |mut out, line| {
                out.extend_from_slice(line.as_bytes());
                out.push(b'\n');
                out
            })
        };
        let got = merge(&join(&base), &join(&ours), &join(&theirs));
        let swapped = merge(&join(&base), &join(&theirs), &join(&ours));
        assert_eq!(got, Some(join(&expected)), "seed {seed}");
        assert_eq!(
            got, swapped,
            "seed {seed}: it does not matter which side is ours"
        );
    }
}
