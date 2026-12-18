//! Finding the change that broke something, by binary search over history.
//!
//! The server lists the first-parent line between a known good changeset and a
//! known bad one, and each step asks the caller's test about one changeset in
//! the middle. With `n` changesets that is about `log2(n)` tests, however
//! large the repository is, and no step needs a checkout unless the test does.

use graftwood_client::{Client, ClientError};
use graftwood_core::ChangesetId;
use graftwood_core::RepoId;
use graftwood_proto::HistoryMode;

/// What a test says about one changeset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Good,
    Bad,
    /// Cannot be tested (it does not build, for instance). Bisecting works
    /// around it.
    Skip,
}

/// What bisecting found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The first bad changeset: everything before it tested good.
    FirstBad {
        changeset: ChangesetId,
        probes: usize,
    },
    /// Skipped changesets leave several that could be the first bad one. They
    /// are listed oldest first.
    Ambiguous {
        candidates: Vec<ChangesetId>,
        probes: usize,
    },
}

#[derive(Debug)]
pub enum BisectError {
    Client(ClientError),
    /// `good` is not part of `bad`'s history.
    NotAncestor,
    /// `good` is part of `bad`'s history, but not on its first-parent line, so
    /// there is no single line of changes to search.
    NotOnFirstParentLine,
    /// There are more changesets between them than the limit.
    TooMany(usize),
    /// The changeset named as good tested bad, or the other way round.
    EndsDisagree {
        changeset: ChangesetId,
        said: Verdict,
    },
    /// The test could not be run.
    Probe(String),
}

impl std::fmt::Display for BisectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Client(e) => write!(f, "{e}"),
            Self::NotAncestor => f.write_str("the good revision is not part of the bad one's history"),
            Self::NotOnFirstParentLine => f.write_str(
                "the good revision is not on the bad one's first-parent line: bisect a branch that changes land on one at a time, such as main",
            ),
            Self::TooMany(n) => write!(f, "there are more than {n} changesets between them"),
            Self::EndsDisagree { changeset, said } => write!(
                f,
                "{} tested {said:?}, so the range does not go from good to bad",
                changeset.to_hex()
            ),
            Self::Probe(why) => write!(f, "the test could not be run: {why}"),
        }
    }
}

impl std::error::Error for BisectError {}

impl From<ClientError> for BisectError {
    fn from(e: ClientError) -> Self {
        Self::Client(e)
    }
}

pub struct Options {
    /// Test `good` and `bad` first, so a wrong guess about either is caught
    /// before the search spends its steps on it.
    pub verify_ends: bool,
    pub max_range: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            verify_ends: true,
            max_range: 100_000,
        }
    }
}

/// The changesets after `good` up to and including `bad`, along the
/// first-parent line, oldest first.
pub fn range(
    client: &mut Client,
    repo: &RepoId,
    good: &ChangesetId,
    bad: &ChangesetId,
    max: usize,
) -> Result<Vec<ChangesetId>, BisectError> {
    if good == bad || !client.is_ancestor(repo, good, bad)? {
        return Err(BisectError::NotAncestor);
    }
    let mut found = Vec::new();
    let mut cursor = None;
    loop {
        let page = client.history(repo, bad, HistoryMode::FirstParent, cursor, 500)?;
        for entry in page.entries {
            if entry.id == *good {
                found.reverse();
                return Ok(found);
            }
            found.push(entry.id);
            if found.len() > max {
                return Err(BisectError::TooMany(max));
            }
        }
        match page.next {
            Some(next) => cursor = Some(next),
            None => return Err(BisectError::NotOnFirstParentLine),
        }
    }
}

/// Find the first bad changeset between `good` and `bad`, asking `test` about
/// those in the middle.
pub fn bisect(
    client: &mut Client,
    repo: &RepoId,
    good: &ChangesetId,
    bad: &ChangesetId,
    options: &Options,
    test: &mut dyn FnMut(&ChangesetId) -> Result<Verdict, String>,
) -> Result<Outcome, BisectError> {
    let line = range(client, repo, good, bad, options.max_range)?;
    search(good, &line, options.verify_ends, test)
}

/// The search itself, over a list of changesets oldest first whose newest
/// member is known (or about to be shown) to be bad.
pub fn search(
    good: &ChangesetId,
    line: &[ChangesetId],
    verify_ends: bool,
    test: &mut dyn FnMut(&ChangesetId) -> Result<Verdict, String>,
) -> Result<Outcome, BisectError> {
    let mut probes = 0;
    let mut ask = |id: &ChangesetId| -> Result<Verdict, BisectError> {
        probes += 1;
        test(id).map_err(BisectError::Probe)
    };
    let newest = line.len() - 1;
    if verify_ends {
        match ask(good)? {
            Verdict::Good => {}
            said => {
                return Err(BisectError::EndsDisagree {
                    changeset: *good,
                    said,
                });
            }
        }
        match ask(&line[newest])? {
            Verdict::Bad => {}
            said => {
                return Err(BisectError::EndsDisagree {
                    changeset: line[newest],
                    said,
                });
            }
        }
    }
    // `lo` is the newest changeset known good (-1 for `good` itself) and `hi`
    // the oldest known bad. The first bad one is in (lo, hi].
    let mut lo: isize = -1;
    let mut hi: isize = newest as isize;
    // Indexes tested and skipped, so a skip is never asked about twice.
    let mut skipped = std::collections::BTreeSet::new();
    while hi - lo > 1 {
        let Some(mid) = pick(lo, hi, &skipped) else {
            let candidates = ((lo + 1)..=hi).map(|i| line[i as usize]).collect();
            return Ok(Outcome::Ambiguous { candidates, probes });
        };
        match ask(&line[mid as usize])? {
            Verdict::Good => lo = mid,
            Verdict::Bad => hi = mid,
            Verdict::Skip => {
                skipped.insert(mid);
            }
        }
    }
    Ok(Outcome::FirstBad {
        changeset: line[hi as usize],
        probes,
    })
}

/// The untested index nearest the middle of (lo, hi), if there is one.
fn pick(lo: isize, hi: isize, skipped: &std::collections::BTreeSet<isize>) -> Option<isize> {
    let middle = lo + (hi - lo) / 2;
    (0..=(hi - lo))
        .flat_map(|d| [middle - d, middle + d])
        .find(|i| *i > lo && *i < hi && !skipped.contains(i))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: usize) -> Vec<ChangesetId> {
        (0..n)
            .map(|i| {
                let mut bytes = [0u8; 32];
                bytes[..2].copy_from_slice(&(i as u16 + 1).to_be_bytes());
                ChangesetId::from_bytes(bytes)
            })
            .collect()
    }

    /// Run the search where everything from index `first_bad` on is bad.
    fn run(n: usize, first_bad: usize, skips: &[usize]) -> (Outcome, Vec<ChangesetId>) {
        let line = ids(n);
        let good = ChangesetId::from_bytes([0xff; 32]);
        let mut asked = Vec::new();
        let mut test = |id: &ChangesetId| {
            asked.push(*id);
            if *id == good {
                return Ok(Verdict::Good);
            }
            let i = line.iter().position(|x| x == id).unwrap();
            Ok(if skips.contains(&i) {
                Verdict::Skip
            } else if i >= first_bad {
                Verdict::Bad
            } else {
                Verdict::Good
            })
        };
        let out = search(&good, &line, true, &mut test).unwrap();
        (out, asked)
    }

    #[test]
    fn it_finds_the_first_bad_changeset_wherever_it_is_with_a_logarithmic_number_of_tests() {
        for n in [1usize, 2, 3, 7, 8, 100, 257] {
            for first_bad in (0..n).step_by((n / 9).max(1)).chain([n - 1]) {
                let (out, asked) = run(n, first_bad, &[]);
                let line = ids(n);
                match out {
                    Outcome::FirstBad { changeset, probes } => {
                        assert_eq!(changeset, line[first_bad], "n={n} first_bad={first_bad}");
                        assert_eq!(probes, asked.len());
                        let bound = (n as f64).log2().ceil() as usize + 2;
                        assert!(probes <= bound + 1, "n={n}: {probes} tests, bound {bound}");
                    }
                    other => panic!("n={n}: {other:?}"),
                }
            }
        }
    }

    #[test]
    fn a_skipped_changeset_is_worked_around_or_reported_as_ambiguous() {
        // A skipped changeset in the way does not stop it finding the answer.
        for skipped in [3, 8, 9, 10] {
            let (out, asked) = run(20, 12, &[skipped]);
            assert!(
                matches!(&out, Outcome::FirstBad { changeset, .. } if *changeset == ids(20)[12]),
                "skip {skipped}: {out:?}"
            );
            assert!(
                !asked.contains(&ids(20)[skipped])
                    || asked.iter().filter(|a| **a == ids(20)[skipped]).count() == 1,
                "asked about a skip twice"
            );
        }
        // A skipped changeset right before the bad one might itself be the first bad one.
        let (out, _) = run(20, 12, &[11]);
        assert!(
            matches!(&out, Outcome::Ambiguous { candidates, .. } if *candidates == ids(20)[11..=12].to_vec()),
            "{out:?}"
        );
        // So might each of several.
        let (out, _) = run(20, 12, &[9, 10, 11]);
        assert!(
            matches!(&out, Outcome::Ambiguous { candidates, .. } if *candidates == ids(20)[9..=12].to_vec()),
            "{out:?}"
        );
        // If the answer itself is skipped, the candidates are named.
        let (out, _) = run(20, 12, &[12]);
        match out {
            // 12 could not be tested and 13 tested bad, so either may be the first.
            Outcome::Ambiguous { candidates, .. } => {
                assert_eq!(candidates, ids(20)[12..=13].to_vec());
            }
            Outcome::FirstBad { changeset, .. } => panic!("claimed {changeset:?}"),
        }
        let (out, _) = run(10, 3, &[2, 3, 4]);
        match out {
            Outcome::Ambiguous { candidates, .. } => {
                assert_eq!(candidates, ids(10)[2..=5].to_vec());
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_ends_are_checked_before_the_search_spends_steps() {
        let line = ids(5);
        let good = ChangesetId::from_bytes([0xff; 32]);
        let mut calls = 0;
        let mut all_bad = |_: &ChangesetId| {
            calls += 1;
            Ok(Verdict::Bad)
        };
        let err = search(&good, &line, true, &mut all_bad).unwrap_err();
        assert!(matches!(
            err,
            BisectError::EndsDisagree {
                said: Verdict::Bad,
                ..
            }
        ));
        assert_eq!(calls, 1, "it stopped at the first end");
        let mut all_good = |_: &ChangesetId| Ok(Verdict::Good);
        let err = search(&good, &line, true, &mut all_good).unwrap_err();
        assert!(
            matches!(&err, BisectError::EndsDisagree { changeset, said: Verdict::Good } if *changeset == line[4])
        );
        // A test that cannot run ends the search at once.
        let mut broken = |_: &ChangesetId| Err("no builder".to_owned());
        assert!(matches!(
            search(&good, &line, false, &mut broken),
            Err(BisectError::Probe(_))
        ));
    }
}
