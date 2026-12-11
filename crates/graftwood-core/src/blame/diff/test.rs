//! Tests for the blame diff: fixed cases, the edit bound, and a comparison with a plain
//! dynamic-programming longest common subsequence on random inputs.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::matching;
use crate::testing::simulation::Rng;

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// The length of a longest common subsequence, by the textbook table.
fn lcs_len<T: Eq>(a: &[T], b: &[T]) -> usize {
    let mut table = vec![vec![0_usize; b.len() + 1]; a.len() + 1];
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            table[i][j] = if a[i - 1] == b[j - 1] {
                table[i - 1][j - 1] + 1
            } else {
                table[i - 1][j].max(table[i][j - 1])
            };
        }
    }
    table[a.len()][b.len()]
}

/// Checks that `pairs` is an increasing run of equal elements.
fn assert_common<T: Eq + std::fmt::Debug>(a: &[T], b: &[T], pairs: &[(usize, usize)]) {
    for pair in pairs.windows(2) {
        assert!(
            pair[0].0 < pair[1].0 && pair[0].1 < pair[1].1,
            "not increasing: {pairs:?}"
        );
    }
    for &(i, j) in pairs {
        assert_eq!(a[i], b[j], "pair {i},{j} is not equal");
    }
}

#[test]
fn identical_empty_and_disjoint_inputs() {
    let a = lines("one\ntwo\nthree\n");
    assert_eq!(matching(&a, &a, 100), [(0, 0), (1, 1), (2, 2)]);
    assert_eq!(matching::<&str>(&[], &[], 100), []);
    assert_eq!(matching(&a, &[], 100), []);
    assert_eq!(matching(&[], &a, 100), []);
    assert_eq!(matching(&lines("a\nb\n"), &lines("c\nd\n"), 100), []);
}

#[test]
fn an_insertion_a_deletion_and_a_replacement() {
    let old = lines("a\nb\nc\nd\n");
    assert_eq!(
        matching(&old, &lines("a\nb\nX\nc\nd\n"), 100),
        [(0, 0), (1, 1), (2, 3), (3, 4)]
    );
    assert_eq!(matching(&old, &lines("a\nd\n"), 100), [(0, 0), (3, 1)]);
    assert_eq!(
        matching(&old, &lines("a\nZ\nc\nd\n"), 100),
        [(0, 0), (2, 2), (3, 3)]
    );
}

#[test]
fn repeated_lines_still_give_a_longest_common_subsequence() {
    let old = lines("x\nx\ny\nx\n");
    let new = lines("x\ny\nx\nx\n");
    let pairs = matching(&old, &new, 100);
    assert_eq!(pairs.len(), lcs_len(&old, &new));
    assert_common(&old, &new, &pairs);
}

#[test]
fn more_edits_than_the_bound_match_only_the_prefix_and_suffix() {
    let old = lines("keep1\na\nb\nc\nd\nkeep2\n");
    let new = lines("keep1\nw\nx\ny\nz\nkeep2\n");
    assert_eq!(matching(&old, &new, 100), [(0, 0), (5, 5)]);
    // Inside the bound, a moved line is found; past it, it is not, and the answer is still common.
    let old = lines("p\nq\nr\ns\nt\nu\n");
    let new = lines("u\np\nq\nr\ns\nt\n");
    assert_eq!(matching(&old, &new, 100).len(), 5);
    let unsearched = matching(&old, &new, 1);
    assert_common(&old, &new, &unsearched);
    assert!(unsearched.len() < 5);
}

#[test]
fn random_inputs_agree_with_the_textbook_table() {
    let mut rng = Rng::new(11);
    for _ in 0..400 {
        let alphabet = 1 + rng.below(5);
        let a: Vec<usize> = (0..rng.below(30)).map(|_| rng.below(alphabet)).collect();
        let b: Vec<usize> = (0..rng.below(30)).map(|_| rng.below(alphabet)).collect();
        let pairs = matching(&a, &b, a.len() + b.len());
        assert_common(&a, &b, &pairs);
        assert_eq!(pairs.len(), lcs_len(&a, &b), "a={a:?} b={b:?}");
    }
}
