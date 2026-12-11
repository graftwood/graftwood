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

/// Myers' algorithm on `a` and `b`, which share no first or last element: the matched pairs, or none
/// when more than `max_edits` edits are needed.
fn shortest_edit<T: Eq>(a: &[T], b: &[T], max_edits: usize) -> Vec<(usize, usize)> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    if n == 0 || m == 0 {
        return Vec::new();
    }
    let limit = max_edits.min((n + m) as usize) as isize;
    let offset = limit + 1;
    let at = |k: isize| (offset + k) as usize;
    // `furthest[at(k)]` is the furthest x reached on diagonal k. The trace keeps the array as it
    // stood before each number of edits, for the walk back.
    let mut furthest = vec![0_isize; (2 * limit + 3) as usize];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=limit {
        trace.push(furthest.clone());
        for k in (-d..=d).step_by(2) {
            let mut x = if k == -d || (k != d && furthest[at(k - 1)] < furthest[at(k + 1)]) {
                furthest[at(k + 1)]
            } else {
                furthest[at(k - 1)] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            furthest[at(k)] = x;
            if x >= n && y >= m {
                return backtrack(&trace, offset, n, m);
            }
        }
    }
    Vec::new()
}

/// Walks the trace from the end to the start, collecting the diagonal runs: the matched pairs.
fn backtrack(trace: &[Vec<isize>], offset: isize, n: isize, m: isize) -> Vec<(usize, usize)> {
    let (mut x, mut y) = (n, m);
    let mut pairs = Vec::new();
    for d in (0..trace.len() as isize).rev() {
        let before = &trace[d as usize];
        let at = |k: isize| (offset + k) as usize;
        let k = x - y;
        let previous_k = if k == -d || (k != d && before[at(k - 1)] < before[at(k + 1)]) {
            k + 1
        } else {
            k - 1
        };
        let previous_x = before[at(previous_k)];
        let previous_y = previous_x - previous_k;
        // The diagonal run after this step's one edit.
        while x > previous_x && y > previous_y {
            x -= 1;
            y -= 1;
            pairs.push((x as usize, y as usize));
        }
        x = previous_x;
        y = previous_y;
    }
    pairs.reverse();
    pairs
}

#[cfg(test)]
mod test;
