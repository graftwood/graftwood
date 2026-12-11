//! A line diff for blame: which lines of an old version survive in a new one.
//!
//! [`matching`] returns the pairs of equal lines of a longest common subsequence, found with
//! Myers' O(ND) algorithm after the common prefix and suffix are set aside. Blame needs only the
//! pairs: a line of the new version with a partner is carried back to the old one, and a line with
//! none was written by the newer changeset.
//!
//! The work and the memory of Myers' algorithm grow with the edit distance `D`, so a pair of versions
//! that differ by more than `max_edits` inserted or deleted lines is not searched: only its prefix and
//! suffix are matched, and the middle is treated as wholly rewritten. That is correct (those lines are
//! credited to the newer changeset) and less precise (a line that moved is not followed).

/// The pairs `(old, new)` of equal lines, in order, of a longest common subsequence of `old` and
/// `new`, when the two differ by at most `max_edits` lines; otherwise the pairs of their common prefix
/// and suffix alone.
#[must_use]
pub(crate) fn matching<T: Eq>(old: &[T], new: &[T], max_edits: usize) -> Vec<(usize, usize)> {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old_middle, new_middle) = (
        &old[prefix..old.len() - suffix],
        &new[prefix..new.len() - suffix],
    );
    let mut pairs: Vec<(usize, usize)> = (0..prefix).map(|at| (at, at)).collect();
    pairs.extend(
        shortest_edit(old_middle, new_middle, max_edits)
            .into_iter()
            .map(|(a, b)| (a + prefix, b + prefix)),
    );
    pairs.extend((0..suffix).map(|at| (old.len() - suffix + at, new.len() - suffix + at)));
    pairs
}

/// A length or an index as the signed number the diagonals are counted in.
fn signed(value: usize) -> isize {
    isize::try_from(value).unwrap_or(isize::MAX)
}

/// A coordinate known to be non-negative, as an index.
fn unsigned(value: isize) -> usize {
    usize::try_from(value).unwrap_or(0)
}

/// Myers' algorithm on `old` and `new`, which share no first or last element: the matched pairs, or
/// none when more than `max_edits` edits are needed.
///
/// A point `(col, row)` is `col` elements into `old` and `row` into `new`; the diagonal it is on is
/// `col - row`. `furthest[diagonal]` is the furthest `col` reached on a diagonal with the edits made so
/// far, and the trace keeps the array as it stood before each number of edits, for the walk back.
fn shortest_edit<T: Eq>(old: &[T], new: &[T], max_edits: usize) -> Vec<(usize, usize)> {
    let (old_len, new_len) = (signed(old.len()), signed(new.len()));
    if old.is_empty() || new.is_empty() {
        return Vec::new();
    }
    let limit = signed(max_edits).min(old_len + new_len);
    let offset = limit + 1;
    let slot = |diagonal: isize| unsigned(offset + diagonal);
    let mut furthest = vec![0_isize; unsigned(2 * limit + 3)];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for edits in 0..=limit {
        trace.push(furthest.clone());
        for diagonal in (-edits..=edits).step_by(2) {
            let mut col = if diagonal == -edits
                || (diagonal != edits
                    && furthest[slot(diagonal - 1)] < furthest[slot(diagonal + 1)])
            {
                furthest[slot(diagonal + 1)]
            } else {
                furthest[slot(diagonal - 1)] + 1
            };
            let mut row = col - diagonal;
            while col < old_len && row < new_len && old[unsigned(col)] == new[unsigned(row)] {
                col += 1;
                row += 1;
            }
            furthest[slot(diagonal)] = col;
            if col >= old_len && row >= new_len {
                return backtrack(&trace, offset, (old_len, new_len));
            }
        }
    }
    Vec::new()
}

/// Walks the trace from the end to the start, collecting the diagonal runs: the matched pairs.
fn backtrack(trace: &[Vec<isize>], offset: isize, end: (isize, isize)) -> Vec<(usize, usize)> {
    let (mut col, mut row) = end;
    let mut pairs = Vec::new();
    for edits in (0..signed(trace.len())).rev() {
        let before = &trace[unsigned(edits)];
        let slot = |diagonal: isize| unsigned(offset + diagonal);
        let diagonal = col - row;
        let previous_diagonal = if diagonal == -edits
            || (diagonal != edits && before[slot(diagonal - 1)] < before[slot(diagonal + 1)])
        {
            diagonal + 1
        } else {
            diagonal - 1
        };
        let previous_col = before[slot(previous_diagonal)];
        let previous_row = previous_col - previous_diagonal;
        // The diagonal run after this step's one edit.
        while col > previous_col && row > previous_row {
            col -= 1;
            row -= 1;
            pairs.push((unsigned(col), unsigned(row)));
        }
        col = previous_col;
        row = previous_row;
    }
    pairs.reverse();
    pairs
}

#[cfg(test)]
mod test;
