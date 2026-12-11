//! The simulation's vocabulary: the generator, what to run, what a run reports,
//! and the typed violation a failed invariant produces.

use std::fmt;

use crate::testing::FaultMode;

/// A small seeded generator (`SplitMix64`), written for the simulation so that its
/// sequence never changes between releases: a seed that failed once must fail the
/// same way when it is rerun.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    /// A generator that starts from `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// The next 64 bits.
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number below `bound`, which must not be zero.
    ///
    /// # Panics
    ///
    /// Panics if `bound` is zero.
    pub fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next_u64() % bound as u64).expect("below a usize bound")
    }
}

/// What a writer does, as a sequence of the engine's own calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriterKind {
    /// Reads the ref, creates a changeset on it, and moves the ref with the
    /// tip it read as `expected`, starting again when it loses.
    Updater,
    /// Creates a changeset on the tip it saw and lands it, which rebases it when
    /// the ref has moved. After a failure it asks whether it landed before it
    /// lands again.
    Lander,
    /// Creates a changeset, rebases it onto the tip, and moves the ref with
    /// `expected`.
    Rebaser,
    /// Lands, as a [`WriterKind::Lander`] does, a changeset that rewrites one line of a
    /// file all editors share, a line no other editor writes, so a landing on a moved
    /// ref must merge by line.
    Editor,
}

/// One simulated writer: what it does, and the ref it works on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriterSpec {
    /// What the writer does.
    pub kind: WriterKind,
    /// The ref it writes.
    pub ref_name: String,
}

impl WriterSpec {
    /// A writer of `kind` on `ref_name`.
    #[must_use]
    pub fn new(kind: WriterKind, ref_name: impl Into<String>) -> Self {
        Self {
            kind,
            ref_name: ref_name.into(),
        }
    }
}

/// What to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The writers, in the order the scheduler numbers them.
    pub writers: Vec<WriterSpec>,
    /// How many steps the scheduler takes: one writer takes one call each.
    pub steps: usize,
    /// A fault to inject: the `n`th durable operation fails in the given mode. A
    /// failure restarts the repository from its stores, as a process restart does.
    pub fault: Option<(usize, FaultMode)>,
}

impl Config {
    /// `writers`, run for `steps` steps with no fault.
    #[must_use]
    pub fn new(writers: Vec<WriterSpec>, steps: usize) -> Self {
        Self {
            writers,
            steps,
            fault: None,
        }
    }

    /// The same run with the `n`th durable operation failing in `mode`.
    #[must_use]
    pub fn with_fault(mut self, n: usize, mode: FaultMode) -> Self {
        self.fault = Some((n, mode));
        self
    }
}

/// The invariant a run broke.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Invariant {
    /// 1. A ref's version rises by exactly one per successful update, and a
    ///    rejected update changes nothing.
    RefVersion,
    /// 2. Of the writers that raced `UpdateRef` on one ref with the same
    ///    `expected`, exactly one succeeded.
    OneWinner,
    /// 3. Every ref's target exists, and so do its parents, trees, and blobs.
    Reachable,
    /// 4. A `Land` that failed and was retried after asking landed once.
    LandedOnce,
    /// 5. Writers on different refs never fail because of each other.
    Independent,
    /// 6. Log sequence numbers are gapless and rise by one.
    LogOrder,
    /// 7. Every editor's last landed edit is on its line of the shared file at the end:
    ///    merging by line loses none.
    EditsKept,
    /// The engine returned an error no writer expects.
    Unexpected,
}

/// A broken invariant, with the seed that reproduces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Violation {
    /// The seed: run it alone to see the failure again.
    pub seed: u64,
    /// The step, counting from 1, after which the check failed.
    pub step: usize,
    /// The invariant.
    pub invariant: Invariant,
    /// What was found.
    pub detail: String,
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "seed {}: invariant {:?} broken at step {}: {}",
            self.seed, self.invariant, self.step, self.detail
        )
    }
}

impl std::error::Error for Violation {}

/// What a run that kept every invariant did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    /// Refs moved.
    pub moves: usize,
    /// Updates that lost a race.
    pub conflicts: usize,
    /// Times the repository was reopened after an injected failure.
    pub restarts: usize,
    /// Failed landings that were looked up in the log before they were tried again.
    pub landing_asks: usize,
    /// Changesets in the log at the end.
    pub changesets: usize,
}
