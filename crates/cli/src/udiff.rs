//! Unified diffs of two versions of a file.

use graftwood_core::linediff::{align, split_lines};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Keep(usize, usize),
    Delete(usize),
    Insert(usize),
}

const CONTEXT: usize = 3;

fn script(old: &[&[u8]], new: &[&[u8]]) -> Vec<Op> {
    let matched = align(old, new);
    let mut ops = Vec::new();
    let mut next_old = 0;
    // Within a stretch between two matched lines, what was removed comes
    // before what was added, as people expect to read it.
    let mut inserts: Vec<usize> = Vec::new();
    for (j, m) in matched.iter().enumerate() {
        match m {
            Some(i) => {
                ops.extend((next_old..*i).map(Op::Delete));
                ops.extend(inserts.drain(..).map(Op::Insert));
                ops.push(Op::Keep(*i, j));
                next_old = i + 1;
            }
            None => inserts.push(j),
        }
    }
    ops.extend((next_old..old.len()).map(Op::Delete));
    ops.extend(inserts.into_iter().map(Op::Insert));
    ops
}

/// The diff of two versions as text in the unified format, or `None` if they
/// are the same. Binary content is described, not shown.
pub fn unified(old_name: &str, new_name: &str, old: &[u8], new: &[u8]) -> Option<String> {
    if old == new {
        return None;
    }
    let header = format!("--- {old_name}\n+++ {new_name}\n");
    if old.contains(&0) || new.contains(&0) {
        return Some(format!("Binary files {old_name} and {new_name} differ\n"));
    }
    let (o, n) = (split_lines(old), split_lines(new));
    let ops = script(&o, &n);
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| !matches!(op, Op::Keep(..)))
        .map(|(i, _)| i)
        .collect();
    if changed.is_empty() {
        // Only a final newline differs.
        return Some(format!(
            "{header}\\ the end of the file differs in its final newline\n"
        ));
    }
    // Group changes whose surrounding context would touch.
    let mut hunks: Vec<(usize, usize)> = Vec::new();
    for &c in &changed {
        let (start, end) = (c.saturating_sub(CONTEXT), (c + CONTEXT + 1).min(ops.len()));
        match hunks.last_mut() {
            Some(last) if start <= last.1 => last.1 = end,
            _ => hunks.push((start, end)),
        }
    }
    let mut out = header;
    for (start, end) in hunks {
        let slice = &ops[start..end];
        let old_start = slice.iter().find_map(|op| match op {
            Op::Keep(i, _) | Op::Delete(i) => Some(*i),
            Op::Insert(_) => None,
        });
        let new_start = slice.iter().find_map(|op| match op {
            Op::Keep(_, j) | Op::Insert(j) => Some(*j),
            Op::Delete(_) => None,
        });
        let old_len = slice
            .iter()
            .filter(|op| matches!(op, Op::Keep(..) | Op::Delete(_)))
            .count();
        let new_len = slice
            .iter()
            .filter(|op| matches!(op, Op::Keep(..) | Op::Insert(_)))
            .count();
        // An empty side is numbered by the line before it.
        let old_at = old_start.map_or_else(
            || {
                ops[..start]
                    .iter()
                    .filter(|op| matches!(op, Op::Keep(..) | Op::Delete(_)))
                    .count()
            },
            |i| i + 1,
        );
        let new_at = new_start.map_or_else(
            || {
                ops[..start]
                    .iter()
                    .filter(|op| matches!(op, Op::Keep(..) | Op::Insert(_)))
                    .count()
            },
            |j| j + 1,
        );
        out.push_str(&format!("@@ -{old_at},{old_len} +{new_at},{new_len} @@\n"));
        for op in slice {
            let (sign, line) = match op {
                Op::Keep(i, _) => (' ', o[*i]),
                Op::Delete(i) => ('-', o[*i]),
                Op::Insert(j) => ('+', n[*j]),
            };
            out.push(sign);
            out.push_str(&String::from_utf8_lossy(line));
            out.push('\n');
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_content_has_no_diff() {
        assert_eq!(unified("a", "b", b"x\ny\n", b"x\ny\n"), None);
    }

    #[test]
    fn a_change_shows_context_and_numbers() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let new = "1\n2\n3\n4\n5\nsix\n7\n8\n9\n10\n";
        let d = unified("a/f", "b/f", old.as_bytes(), new.as_bytes()).unwrap();
        assert_eq!(
            d,
            "--- a/f\n+++ b/f\n@@ -3,7 +3,7 @@\n 3\n 4\n 5\n-6\n+six\n 7\n 8\n 9\n"
        );
    }

    #[test]
    fn distant_changes_are_separate_hunks_and_near_ones_are_joined() {
        let numbered = |changes: &[(usize, &str)]| -> String {
            (1..=30)
                .map(|i| match changes.iter().find(|(n, _)| *n == i) {
                    Some((_, text)) => format!("{text}\n"),
                    None => format!("line {i}\n"),
                })
                .collect()
        };
        let hunks = |a: &str, b: &str| {
            unified("a", "b", a.as_bytes(), b.as_bytes())
                .unwrap()
                .matches("@@ -")
                .count()
        };
        let old = numbered(&[]);
        assert_eq!(
            hunks(&old, &numbered(&[(2, "two"), (29, "twenty-nine")])),
            2
        );
        assert_eq!(hunks(&old, &numbered(&[(10, "ten"), (14, "fourteen")])), 1);
    }

    #[test]
    fn new_and_removed_files() {
        assert_eq!(
            unified("/dev/null", "b/f", b"", b"a\nb\n").unwrap(),
            "--- /dev/null\n+++ b/f\n@@ -0,0 +1,2 @@\n+a\n+b\n"
        );
        assert_eq!(
            unified("a/f", "/dev/null", b"a\nb\n", b"").unwrap(),
            "--- a/f\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n"
        );
    }

    #[test]
    fn binary_files_are_described() {
        assert_eq!(
            unified("a", "b", b"x\0", b"y\0").unwrap(),
            "Binary files a and b differ\n"
        );
    }

    #[test]
    fn a_difference_only_in_the_final_newline_is_reported() {
        let d = unified("a", "b", b"x\ny", b"x\ny\n").unwrap();
        assert!(d.contains("final newline"), "{d}");
    }

    /// Applying a diff to the old text must give the new text.
    fn apply(old: &str, diff: &str) -> String {
        let old_lines: Vec<&str> = old.lines().collect();
        let mut out: Vec<String> = Vec::new();
        let mut at = 0usize;
        for line in diff.lines().skip(2) {
            if let Some(rest) = line.strip_prefix("@@ -") {
                let start: usize = rest.split([',', ' ']).next().unwrap().parse().unwrap();
                let start = start.max(1) - usize::from(rest.starts_with("0,"));
                while at < start.saturating_sub(1) && at < old_lines.len() {
                    out.push(old_lines[at].to_owned());
                    at += 1;
                }
                if rest.starts_with("0,") {
                    at = 0;
                }
            } else if let Some(l) = line.strip_prefix('+') {
                out.push(l.to_owned());
            } else if line.starts_with('-') {
                at += 1;
            } else if let Some(l) = line.strip_prefix(' ') {
                out.push(l.to_owned());
                at += 1;
            }
        }
        while at < old_lines.len() {
            out.push(old_lines[at].to_owned());
            at += 1;
        }
        out.iter().map(|l| format!("{l}\n")).collect()
    }

    #[test]
    fn applying_a_diff_reproduces_the_new_text() {
        let cases = [
            ("a\nb\nc\nd\ne\n", "a\nB\nc\nd\ne\nf\n"),
            ("1\n2\n3\n", "0\n1\n2\n3\n"),
            ("x\n", ""),
            ("", "x\ny\n"),
            ("a\nb\na\nb\na\n", "b\na\nb\n"),
        ];
        for (old, new) in cases {
            let d = unified("a", "b", old.as_bytes(), new.as_bytes()).unwrap();
            assert_eq!(apply(old, &d), new, "{old:?} -> {new:?}\n{d}");
        }
    }
}
