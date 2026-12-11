//! A three-way merge of text by line (`docs/specs/graftwood-text-merge.md`).
//!
//! [`merge`] takes the common `base` of a file and the two versions made from it, `ours` and
//! `theirs`, and answers with the merged bytes, or `None` when the edits conflict or the files are
//! not text the merge handles. Each side is diffed against the base with the blame engine's line
//! diff, and the gaps between matched lines become **hunks**: a range of base lines replaced by new
//! lines. Hunks are walked in base order. One side's hunk is taken. Two hunks conflict when their
//! base ranges intersect as closed intervals, which covers overlapping, adjacent, and same-point
//! edits, unless both sides made the same edit, which is taken once.
//!
//! A line keeps its newline, so a final line without one is a different line from the same text
//! with one, and adding or removing the final newline is an edit to that line.

use crate::blame::diff::matching;

/// The largest file, in bytes, the merge reads.
pub(crate) const MAX_BYTES: usize = 4 << 20;
/// The most lines in a file the merge reads.
pub(crate) const MAX_LINES: usize = 50_000;
/// The edit distance past which a side is treated as rewritten between its first and last change.
const MAX_EDITS: usize = 1_000;

/// One side's replacement of base lines `start..end` by `lines`.
#[derive(Clone, PartialEq, Eq)]
struct Hunk<'a> {
    start: usize,
    end: usize,
    lines: &'a [&'a [u8]],
}

/// Merges `ours` and `theirs`, both made from `base`; `None` when they conflict or any of the three is
/// not UTF-8 text without a NUL byte, or is over the bounds.
#[must_use]
pub(crate) fn merge(base: &[u8], ours: &[u8], theirs: &[u8]) -> Option<Vec<u8>> {
    let base = lines_of(base)?;
    let ours = lines_of(ours)?;
    let theirs = lines_of(theirs)?;
    let mine = hunks(&base, &ours);
    let yours = hunks(&base, &theirs);
    let mut all: Vec<(bool, &Hunk<'_>)> = mine
        .iter()
        .map(|hunk| (true, hunk))
        .chain(yours.iter().map(|hunk| (false, hunk)))
        .collect();
    all.sort_by_key(|(side, hunk)| (hunk.start, hunk.end, *side));
    let mut merged: Vec<u8> = Vec::new();
    let mut cursor = 0;
    let mut previous: Option<(bool, &Hunk<'_>)> = None;
    for (side, hunk) in all {
        if let Some((previous_side, last)) = previous
            && hunk.start <= last.end
        {
            if previous_side != side && last == hunk {
                continue;
            }
            return None;
        }
        for line in &base[cursor..hunk.start] {
            merged.extend_from_slice(line);
        }
        for line in hunk.lines {
            merged.extend_from_slice(line);
        }
        cursor = hunk.end;
        previous = Some((side, hunk));
    }
    for line in &base[cursor..] {
        merged.extend_from_slice(line);
    }
    Some(merged)
}

/// The lines of text, each with its newline; `None` for a file that is not text or is over the bounds.
fn lines_of(bytes: &[u8]) -> Option<Vec<&[u8]>> {
    if bytes.len() > MAX_BYTES || bytes.contains(&0) || std::str::from_utf8(bytes).is_err() {
        return None;
    }
    let lines: Vec<&[u8]> = bytes.split_inclusive(|byte| *byte == b'\n').collect();
    (lines.len() <= MAX_LINES).then_some(lines)
}

/// The hunks that turn `base` into `side`: the gaps between consecutive matched lines.
fn hunks<'a>(base: &[&[u8]], side: &'a [&'a [u8]]) -> Vec<Hunk<'a>> {
    let mut pairs = matching(base, side, MAX_EDITS);
    pairs.push((base.len(), side.len()));
    let mut hunks = Vec::new();
    let (mut next_base, mut next_side) = (0, 0);
    for (at_base, at_side) in pairs {
        if at_base > next_base || at_side > next_side {
            hunks.push(Hunk {
                start: next_base,
                end: at_base,
                lines: &side[next_side..at_side],
            });
        }
        next_base = at_base + 1;
        next_side = at_side + 1;
    }
    hunks
}

#[cfg(test)]
mod test;
