//! Three-way merging of text files (task 5.9, ADR 0037).
//!
//! Given a common ancestor and two edited versions, `merge3` combines the
//! edits. Lines both sides left alone anchor the merge, and between two
//! anchors each side either kept the ancestor's lines or replaced them. If only
//! one side changed a stretch, its version is taken. If both made the same
//! change, that is taken once. If both changed it differently, the stretch is
//! a conflict and both versions are written between markers:
//!
//! ```text
//! <<<<<<< ours
//! (our lines)
//! =======
//! (their lines)
//! >>>>>>> theirs
//! ```
//!
//! Anchors come from the line matching in `graftwood_core::linediff`, which is
//! exact for any difference up to a couple of thousand lines. Beyond that
//! some matching lines are not recognised and show up as conflicts, never as
//! a wrong merge.

use graftwood_core::linediff::{align, split_lines};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Merge {
    /// The edits combine without conflict.
    Clean(Vec<u8>),
    /// Some stretches conflict. The content has markers, and `conflicts` is
    /// how many stretches there are.
    Conflicted { content: Vec<u8>, conflicts: usize },
    /// The content is not text, so it cannot be merged by lines.
    NotText,
}

fn is_text(content: &[u8]) -> bool {
    !content[..content.len().min(8192)].contains(&0)
}

/// Merge `ours` and `theirs`, both edits of `base`.
pub fn merge3(base: &[u8], ours: &[u8], theirs: &[u8]) -> Merge {
    if !is_text(base) || !is_text(ours) || !is_text(theirs) {
        return Merge::NotText;
    }
    if ours == theirs {
        return Merge::Clean(ours.to_vec());
    }
    if ours == base {
        return Merge::Clean(theirs.to_vec());
    }
    if theirs == base {
        return Merge::Clean(ours.to_vec());
    }

    let (b, o, t) = (split_lines(base), split_lines(ours), split_lines(theirs));
    // For each base line, where it is in each side, if it survived there.
    let place = |side: &[&[u8]]| -> Vec<Option<usize>> {
        let mut at = vec![None; b.len()];
        for (j, matched) in align(&b, side).iter().enumerate() {
            if let Some(i) = matched {
                at[*i] = Some(j);
            }
        }
        at
    };
    let (in_o, in_t) = (place(&o), place(&t));

    let mut out: Vec<&[u8]> = Vec::new();
    let mut conflicts = 0;
    // Positions just after the last anchor in each of the three.
    let (mut bi, mut oi, mut ti) = (0usize, 0usize, 0usize);
    let mut anchors: Vec<(usize, usize, usize)> = (0..b.len())
        .filter_map(|i| Some((i, in_o[i]?, in_t[i]?)))
        .collect();
    anchors.push((b.len(), o.len(), t.len()));

    for (ab, ao, at) in anchors {
        let (base_part, our_part, their_part) = (&b[bi..ab], &o[oi..ao], &t[ti..at]);
        if our_part == base_part {
            out.extend_from_slice(their_part);
        } else if their_part == base_part || our_part == their_part {
            out.extend_from_slice(our_part);
        } else {
            conflicts += 1;
            out.push(b"<<<<<<< ours");
            out.extend_from_slice(our_part);
            out.push(b"=======");
            out.extend_from_slice(their_part);
            out.push(b">>>>>>> theirs");
        }
        if ab < b.len() {
            out.push(b[ab]);
        }
        (bi, oi, ti) = (ab + 1, ao + 1, at + 1);
    }

    // A final newline is kept if the side that changed the end had one.
    let ends_with_newline = |c: &[u8]| c.ends_with(b"\n");
    let newline = if ours != base {
        ends_with_newline(ours)
    } else {
        ends_with_newline(theirs)
    };
    let mut content = Vec::new();
    for (i, line) in out.iter().enumerate() {
        content.extend_from_slice(line);
        if i + 1 < out.len() || newline {
            content.push(b'\n');
        }
    }
    if conflicts == 0 {
        Merge::Clean(content)
    } else {
        Merge::Conflicted { content, conflicts }
    }
}

/// Whether text still contains the markers `merge3` writes, which a person
/// resolving a conflict should have removed.
pub fn has_conflict_markers(content: &[u8]) -> bool {
    content.split(|b| *b == b'\n').any(|line| {
        line.starts_with(b"<<<<<<< ") || line == b"=======" || line.starts_with(b">>>>>>> ")
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn merged(base: &str, ours: &str, theirs: &str) -> Merge {
        merge3(base.as_bytes(), ours.as_bytes(), theirs.as_bytes())
    }

    fn clean(base: &str, ours: &str, theirs: &str) -> String {
        match merged(base, ours, theirs) {
            Merge::Clean(c) => String::from_utf8(c).unwrap(),
            other => panic!("expected a clean merge, got {other:?}"),
        }
    }

    #[test]
    fn edits_in_different_places_combine() {
        let base = "a\nb\nc\nd\ne\n";
        assert_eq!(
            clean(base, "A\nb\nc\nd\ne\n", "a\nb\nc\nd\nE\n"),
            "A\nb\nc\nd\nE\n"
        );
        assert_eq!(
            clean(base, "a\nb\nc\nd\nE\n", "A\nb\nc\nd\ne\n"),
            "A\nb\nc\nd\nE\n"
        );
    }

    #[test]
    fn insertions_and_deletions_combine() {
        let base = "1\n2\n3\n4\n5\n6\n";
        let ours = "1\nnew\n2\n3\n4\n5\n6\n";
        let theirs = "1\n2\n3\n4\n6\n";
        assert_eq!(clean(base, ours, theirs), "1\nnew\n2\n3\n4\n6\n");
    }

    #[test]
    fn the_same_change_on_both_sides_is_taken_once() {
        let base = "a\nb\nc\n";
        assert_eq!(clean(base, "a\nB\nc\n", "a\nB\nc\n"), "a\nB\nc\n");
        assert_eq!(
            clean(base, "a\nB\nc\nd\n", "a\nB\nc\n"),
            "a\nB\nc\nd\n",
            "same change plus more on one side"
        );
    }

    #[test]
    fn only_one_side_changing_takes_that_side() {
        assert_eq!(clean("a\nb\n", "a\nb\n", "a\nX\n"), "a\nX\n");
        assert_eq!(clean("a\nb\n", "a\nX\n", "a\nb\n"), "a\nX\n");
        assert_eq!(clean("", "x\n", ""), "x\n");
    }

    #[test]
    fn different_changes_to_the_same_lines_conflict_with_markers() {
        let Merge::Conflicted { content, conflicts } =
            merged("a\nb\nc\n", "a\nours\nc\n", "a\ntheirs\nc\n")
        else {
            panic!("expected a conflict")
        };
        assert_eq!(conflicts, 1);
        assert_eq!(
            String::from_utf8(content).unwrap(),
            "a\n<<<<<<< ours\nours\n=======\ntheirs\n>>>>>>> theirs\nc\n"
        );
    }

    #[test]
    fn a_change_and_a_deletion_of_the_same_line_conflict() {
        let Merge::Conflicted { content, .. } = merged("a\nb\nc\n", "a\nB\nc\n", "a\nc\n") else {
            panic!()
        };
        assert_eq!(
            String::from_utf8(content).unwrap(),
            "a\n<<<<<<< ours\nB\n=======\n>>>>>>> theirs\nc\n"
        );
    }

    #[test]
    fn several_conflicts_are_counted_and_clean_parts_between_them_merge() {
        let base = "1\n2\n3\n4\n5\n6\n7\n";
        let ours = "1\nO2\n3\n4\n5\nO6\n7\nours-end\n";
        let theirs = "1\nT2\n3\nT4\n5\nT6\n7\n";
        let Merge::Conflicted { content, conflicts } = merged(base, ours, theirs) else {
            panic!()
        };
        assert_eq!(conflicts, 2);
        let text = String::from_utf8(content).unwrap();
        assert!(
            text.contains("T4"),
            "their edit between the conflicts merged cleanly: {text}"
        );
        assert!(text.ends_with("ours-end\n"));
    }

    #[test]
    fn binary_content_is_not_merged() {
        assert_eq!(merge3(b"a\0b", b"a\0c", b"a\0d"), Merge::NotText);
        assert_eq!(merge3(b"abc", b"abd", b"ab\0"), Merge::NotText);
    }

    #[test]
    fn a_missing_final_newline_is_kept_as_the_changing_side_had_it() {
        assert_eq!(clean("a\nb\n", "a\nb", "a\nb\n"), "a\nb");
        assert_eq!(clean("a\nb\n", "a\nb\n", "a\nb"), "a\nb");
    }

    #[test]
    fn markers_are_recognised_but_lookalikes_are_not() {
        assert!(has_conflict_markers(
            b"x\n<<<<<<< ours\ny\n=======\nz\n>>>>>>> theirs\n"
        ));
        assert!(has_conflict_markers(b"=======\n"));
        assert!(!has_conflict_markers(b"x <<<<<<< not at the start\n"));
        assert!(!has_conflict_markers(b"==========\nsetext heading\n"));
        assert!(!has_conflict_markers(b""));
    }

    fn lines() -> impl Strategy<Value = Vec<&'static str>> {
        prop::collection::vec(
            prop::sample::select(vec!["a", "b", "c", "d", "e", "f", "g"]),
            0..10,
        )
    }

    fn text(lines: &[&str]) -> String {
        lines.iter().map(|l| format!("{l}\n")).collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(200))]

        #[test]
        fn merging_with_an_unchanged_side_gives_the_other(base in lines(), edit in lines()) {
            let (b, e) = (text(&base), text(&edit));
            prop_assert_eq!(clean(&b, &b, &e), e.clone());
            prop_assert_eq!(clean(&b, &e, &b), e);
        }

        #[test]
        fn identical_edits_merge_to_themselves(base in lines(), edit in lines()) {
            let (b, e) = (text(&base), text(&edit));
            prop_assert_eq!(clean(&b, &e, &e), e);
        }

        #[test]
        fn merging_is_symmetric_except_for_which_side_is_which(base in lines(), x in lines(), y in lines()) {
            let (b, x, y) = (text(&base), text(&x), text(&y));
            match (merged(&b, &x, &y), merged(&b, &y, &x)) {
                (Merge::Clean(one), Merge::Clean(two)) => prop_assert_eq!(one, two),
                (Merge::Conflicted { conflicts: c1, .. }, Merge::Conflicted { conflicts: c2, .. }) => prop_assert_eq!(c1, c2),
                (a, b2) => prop_assert!(false, "asymmetric: {a:?} vs {b2:?}"),
            }
        }

        #[test]
        fn a_conflict_free_merge_keeps_every_line_both_sides_kept(
            base in prop::collection::vec(prop::sample::select(vec!["a", "b", "c", "d", "e", "f", "g"]), 1..10),
            insert_at in 0usize..10,
            extra in "[xyz]{1,3}",
        ) {
            // Ours inserts a line before the last line, theirs appends one
            // after it. Those are different places, so the merge must be clean
            // and hold both. (Two insertions at the same place do conflict.)
            let mut ours = base.clone();
            let at = insert_at % ours.len();
            let inserted = format!("ours-{extra}");
            let (b, t) = (text(&base), format!("{}theirs-{extra}\n", text(&base)));
            let mut o_lines: Vec<String> = ours.drain(..).map(String::from).collect();
            o_lines.insert(at, inserted.clone());
            let o = o_lines.iter().map(|l| format!("{l}\n")).collect::<String>();
            let result = clean(&b, &o, &t);
            let (has_ours, has_theirs) = (result.contains(&format!("{inserted}\n")), result.contains(&format!("theirs-{extra}\n")));
            prop_assert!(has_ours && has_theirs);
            prop_assert_eq!(result.lines().count(), base.len() + 2);
        }
    }
}
