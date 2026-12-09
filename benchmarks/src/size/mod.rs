//! `CommitSize`: how many bytes a commit sends, for commits of varying size.
//!
//! The first goal of Graftwood is that a write costs what the change costs, not what the
//! repository costs. Wall-clock medians hide the spread and say nothing about bytes, so this
//! makes a fixed series of commits to one synthetic repository, the first of one file and
//! the last of a hundred or more, and records the bytes each one sent: for Graftwood the
//! request bytes `gw` wrote to the server, and for git the size of the pack a push of that
//! commit would send, against the commit before it. The report shows the median, the 90th and
//! the 99th percentile of each backend.
//!
//! The series is a function of the fixture alone, so the same fixture gives the same sizes
//! on every run. The git number is a pack to one remote with the previous commit as its base;
//! it is not a measure of every git workflow.

use crate::Fixture;

/// How many commits the scenario makes.
pub const COMMITS: usize = 12;

/// How many files each commit changes: a Fibonacci-like series, so the sizes span two orders
/// of magnitude, capped at the fixture's size and never zero.
#[must_use]
pub fn change_counts(files: usize) -> Vec<usize> {
    let mut series = vec![1, 1];
    while series.len() < COMMITS {
        let next = series[series.len() - 1] + series[series.len() - 2];
        series.push(next);
    }
    series
        .into_iter()
        .map(|count| count.min(files).max(1))
        .collect()
}

/// The files commit `index` changes and what it writes to each: a window of the fixture's
/// files that moves from commit to commit, rewritten with text of the file's own size.
#[must_use]
pub fn edits(fixture: &Fixture, index: usize) -> Vec<(String, Vec<u8>)> {
    let files = fixture.files();
    if files.is_empty() {
        return Vec::new();
    }
    let count = change_counts(files.len())[index];
    let start = (index * 37) % files.len();
    (0..count)
        .map(|offset| {
            let file = &files[(start + offset) % files.len()];
            let mut state = (index as u64) << 32 | offset as u64;
            let contents = (0..file.contents.len())
                .map(|_| {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1_442_695_040_888_963_407);
                    b' ' + u8::try_from((state >> 33) % 95).unwrap_or(0)
                })
                .collect();
            (file.path.clone(), contents)
        })
        .collect()
}

/// The `pct`th percentile of `values` by the nearest-rank method: the smallest value with at
/// least `pct` percent of the values at or below it. The median (`50`) is the lower middle
/// value for an even count, as the timing medians are. `None` for no values.
#[must_use]
pub fn percentile(values: &[u64], pct: u32) -> Option<u64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let rank = (sorted.len() * pct as usize).div_ceil(100).max(1);
    Some(sorted[rank - 1])
}

/// The sizes one backend sent, in commit order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizeMeasurement {
    /// The backend, such as `git`.
    pub backend: &'static str,
    /// Bytes sent for each commit.
    pub bytes: Vec<u64>,
}

impl SizeMeasurement {
    /// The median commit.
    #[must_use]
    pub fn median(&self) -> Option<u64> {
        percentile(&self.bytes, 50)
    }

    /// The 90th percentile.
    #[must_use]
    pub fn p90(&self) -> Option<u64> {
        percentile(&self.bytes, 90)
    }

    /// The 99th percentile.
    #[must_use]
    pub fn p99(&self) -> Option<u64> {
        percentile(&self.bytes, 99)
    }
}

#[cfg(test)]
mod test;
