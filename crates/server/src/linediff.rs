//! Matching the lines of two versions of a file (used by blame, task 4.6).
//!
//! [`align`] finds a longest common subsequence of lines with Myers' O(ND)
//! algorithm after trimming the common start and end, which is where nearly
//! all the lines of a typical edit are. If the middle differs by more than
//! [`MAX_EDIT_DISTANCE`] lines it gives up on matching the middle, which is
//! safe: unmatched lines are treated as new, so blame may name a later
//! changeset than strictly necessary but never a wrong one.

use std::collections::HashMap;

/// The most differing lines in the middle of a file that are matched exactly.
pub const MAX_EDIT_DISTANCE: usize = 2000;

/// Split content into lines on `\n`, without the terminators. A final line
/// without a terminator counts, and a terminator at the very end does not
/// start another line. Empty content has no lines.
pub fn split_lines(content: &[u8]) -> Vec<&[u8]> {
    if content.is_empty() {
        return Vec::new();
    }
    let body = content.strip_suffix(b"\n").unwrap_or(content);
    body.split(|b| *b == b'\n').collect()
}

/// For each line of `new`, the index of the line of `old` it matches, in
/// increasing order on both sides, or `None` if it is new.
pub fn align<'a>(old: &[&'a [u8]], new: &[&'a [u8]]) -> Vec<Option<usize>> {
    let mut result = vec![None; new.len()];

    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let max_suffix = old.len().min(new.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(new.iter().rev())
        .take(max_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    for (i, slot) in result.iter_mut().enumerate().take(prefix) {
        *slot = Some(i);
    }
    for i in 0..suffix {
        result[new.len() - 1 - i] = Some(old.len() - 1 - i);
    }

    let old_mid = &old[prefix..old.len() - suffix];
    let new_mid = &new[prefix..new.len() - suffix];
    if old_mid.is_empty() || new_mid.is_empty() {
        return result;
    }
    // Compare small integers instead of byte strings.
    let mut ids: HashMap<&[u8], u32> = HashMap::new();
    let mut numbers = |lines: &[&'a [u8]]| -> Vec<u32> {
        lines
            .iter()
            .map(|line| {
                let next = ids.len() as u32;
                *ids.entry(line).or_insert(next)
            })
            .collect()
    };
    let a = numbers(old_mid);
    let b = numbers(new_mid);
    if let Some(pairs) = myers(&a, &b, MAX_EDIT_DISTANCE) {
        for (i, j) in pairs {
            result[prefix + j] = Some(prefix + i);
        }
    }
    result
}

/// Matching index pairs `(i, j)` with `a[i] == b[j]`, increasing in both, of
/// a longest common subsequence, or `None` if `a` and `b` differ by more than
/// `max_d` insertions and deletions.
pub fn myers(a: &[u32], b: &[u32], max_d: usize) -> Option<Vec<(usize, usize)>> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (a.len() + b.len()).min(max_d) as isize;
    let offset = max + 1;
    let mut v = vec![0isize; (2 * max + 3) as usize];
    let mut trace: Vec<Vec<isize>> = Vec::new();

    for d in 0..=max {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let index = |k: isize| (offset + k) as usize;
            let mut x = if k == -d || (k != d && v[index(k - 1)] < v[index(k + 1)]) {
                v[index(k + 1)]
            } else {
                v[index(k - 1)] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[index(k)] = x;
            if x >= n && y >= m {
                return Some(backtrack(a, b, &trace, d, offset));
            }
            k += 2;
        }
    }
    None
}

fn backtrack(
    a: &[u32],
    b: &[u32],
    trace: &[Vec<isize>],
    final_d: isize,
    offset: isize,
) -> Vec<(usize, usize)> {
    let (mut x, mut y) = (a.len() as isize, b.len() as isize);
    let mut matches = Vec::new();
    for d in (1..=final_d).rev() {
        let v = &trace[d as usize];
        let index = |k: isize| (offset + k) as usize;
        let k = x - y;
        let prev_k = if k == -d || (k != d && v[index(k - 1)] < v[index(k + 1)]) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = v[index(prev_k)];
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            matches.push(((x - 1) as usize, (y - 1) as usize));
            x -= 1;
            y -= 1;
        }
        x = prev_x;
        y = prev_y;
    }
    while x > 0 && y > 0 {
        matches.push(((x - 1) as usize, (y - 1) as usize));
        x -= 1;
        y -= 1;
    }
    matches.reverse();
    matches
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn lcs_len(a: &[u32], b: &[u32]) -> usize {
        let mut table = vec![vec![0usize; b.len() + 1]; a.len() + 1];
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

    #[test]
    fn lines_split_the_way_editors_count_them() {
        assert_eq!(split_lines(b""), Vec::<&[u8]>::new());
        assert_eq!(split_lines(b"a"), [&b"a"[..]]);
        assert_eq!(split_lines(b"a\n"), [&b"a"[..]]);
        assert_eq!(split_lines(b"a\nb"), [&b"a"[..], b"b"]);
        assert_eq!(split_lines(b"a\n\nb\n"), [&b"a"[..], b"", b"b"]);
        assert_eq!(split_lines(b"\n"), [&b""[..]]);
        assert_eq!(split_lines(b"\n\n"), [&b""[..], b""]);
    }

    #[test]
    fn a_simple_edit_keeps_the_lines_around_it() {
        let old = split_lines(b"a\nb\nc\nd\n");
        let new = split_lines(b"a\nb\nX\nd\n");
        assert_eq!(align(&old, &new), [Some(0), Some(1), None, Some(3)]);
        let inserted = split_lines(b"a\nnew\nb\nc\nd\n");
        assert_eq!(
            align(&old, &inserted),
            [Some(0), None, Some(1), Some(2), Some(3)]
        );
        assert_eq!(align(&old, &[]), Vec::<Option<usize>>::new());
        assert_eq!(align(&[], &new), [None; 4]);
        assert_eq!(align(&old, &old), [Some(0), Some(1), Some(2), Some(3)]);
    }

    #[test]
    fn repeated_lines_are_matched_in_order() {
        let old = split_lines(b"x\nx\nx\n");
        let new = split_lines(b"x\nx\n");
        let aligned = align(&old, &new);
        assert_eq!(aligned.iter().flatten().count(), 2);
        assert!(aligned.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn a_huge_difference_matches_nothing_in_the_middle_but_keeps_the_ends() {
        let old_text: String = (0..3000).map(|i| format!("old{i}\n")).collect();
        let new_text: String = (0..3000).map(|i| format!("new{i}\n")).collect();
        let old_all = format!("top\n{old_text}bottom\n");
        let new_all = format!("top\n{new_text}bottom\n");
        let (old, new) = (
            split_lines(old_all.as_bytes()),
            split_lines(new_all.as_bytes()),
        );
        let aligned = align(&old, &new);
        assert_eq!(aligned[0], Some(0));
        assert_eq!(aligned[3001], Some(3001));
        assert!(aligned[1..3001].iter().all(Option::is_none));
    }

    proptest! {
        #[test]
        fn myers_finds_a_longest_common_subsequence(
            a in prop::collection::vec(0u32..4, 0..40),
            b in prop::collection::vec(0u32..4, 0..40),
        ) {
            let pairs = myers(&a, &b, 1000).unwrap();
            prop_assert!(pairs.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
            prop_assert!(pairs.iter().all(|&(i, j)| a[i] == b[j]));
            prop_assert_eq!(pairs.len(), lcs_len(&a, &b));
        }

        #[test]
        fn align_is_a_valid_matching_whatever_the_input(
            old in prop::collection::vec(prop::sample::select(vec!["a", "b", "c", "d"]), 0..30),
            new in prop::collection::vec(prop::sample::select(vec!["a", "b", "c", "d"]), 0..30),
        ) {
            let old: Vec<&[u8]> = old.iter().map(|s| s.as_bytes()).collect();
            let new: Vec<&[u8]> = new.iter().map(|s| s.as_bytes()).collect();
            let aligned = align(&old, &new);
            prop_assert_eq!(aligned.len(), new.len());
            let mut last: Option<usize> = None;
            for (j, m) in aligned.iter().enumerate() {
                if let Some(i) = *m {
                    prop_assert_eq!(old[i], new[j]);
                    prop_assert!(last.is_none_or(|l| i > l), "not increasing");
                    last = Some(i);
                }
            }
            // The matching is a longest one.
            let ids = |xs: &[&[u8]]| -> Vec<u32> { xs.iter().map(|x| u32::from(x[0])).collect() };
            prop_assert_eq!(aligned.iter().flatten().count(), lcs_len(&ids(&old), &ids(&new)));
        }
    }
}
