//! The seeded concurrency runs, against the public API: a fixed set of seeds for each
//! scenario in the contract run, and `GRAFTWOOD_SIM_SEEDS` for a longer search.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use graftwood_core::testing::FaultMode;
use graftwood_core::testing::simulation::{Config, WriterKind, WriterSpec, run};

/// Steps each run takes.
const STEPS: usize = 200;

/// How many seeds to run per scenario: 64 unless `GRAFTWOOD_SIM_SEEDS` says otherwise.
fn seeds() -> u64 {
    std::env::var("GRAFTWOOD_SIM_SEEDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(64)
}

fn spec(kind: WriterKind, name: &str) -> WriterSpec {
    WriterSpec::new(kind, name)
}

/// Runs `config` under every seed and panics with the first violation, which names its seed.
fn all_seeds(config: &Config) -> (usize, usize) {
    let (mut moves, mut conflicts) = (0, 0);
    for seed in 0..seeds() {
        let report = run(seed, config).unwrap_or_else(|violation| panic!("{violation}"));
        moves += report.moves;
        conflicts += report.conflicts;
    }
    (moves, conflicts)
}

#[test]
fn three_writers_on_one_ref_keep_every_invariant() {
    let config = Config::new(
        vec![
            spec(WriterKind::Updater, "main"),
            spec(WriterKind::Lander, "main"),
            spec(WriterKind::Rebaser, "main"),
        ],
        STEPS,
    );
    let (moves, conflicts) = all_seeds(&config);
    assert!(moves > 0, "the writers moved the ref");
    assert!(conflicts > 0, "and raced: the runs explored contention");
}

#[test]
fn three_writers_on_different_refs_never_conflict() {
    let config = Config::new(
        vec![
            spec(WriterKind::Updater, "main"),
            spec(WriterKind::Lander, "release/1"),
            spec(WriterKind::Rebaser, "release/2"),
        ],
        STEPS,
    );
    let (moves, conflicts) = all_seeds(&config);
    assert!(moves > 0);
    assert_eq!(conflicts, 0, "refs are independent");
}

#[test]
fn writers_that_lose_a_durable_operation_ask_before_they_retry() {
    for mode in [FaultMode::BeforeWrite, FaultMode::AfterWrite] {
        for fault_at in [3, 11, 25, 60] {
            let config = Config::new(
                vec![
                    spec(WriterKind::Updater, "main"),
                    spec(WriterKind::Lander, "main"),
                    spec(WriterKind::Rebaser, "main"),
                ],
                STEPS,
            )
            .with_fault(fault_at, mode);
            // Eight fault points times the seeds is many runs, so each takes a quarter of them.
            for seed in 0..(seeds() / 4).max(1) {
                let report = run(seed, &config)
                    .unwrap_or_else(|violation| panic!("{mode:?} at {fault_at}: {violation}"));
                assert_eq!(report.restarts, 1);
            }
        }
    }
}

#[test]
fn a_landing_that_failed_is_looked_up_in_the_log_before_it_is_tried_again() {
    // A lander alone on a ref, with a durable operation failing at each point in turn: some of
    // those points fall inside a `Land`, and the harness must ask the log whether it took effect.
    let mut asked = 0;
    for mode in [FaultMode::BeforeWrite, FaultMode::AfterWrite] {
        for fault_at in 1..=24 {
            let config =
                Config::new(vec![spec(WriterKind::Lander, "main")], 40).with_fault(fault_at, mode);
            for seed in 0..4 {
                let report = run(seed, &config)
                    .unwrap_or_else(|violation| panic!("{mode:?} at {fault_at}: {violation}"));
                asked += report.landing_asks;
            }
        }
    }
    assert!(
        asked > 0,
        "no run reached a failed landing, so invariant 4 was never exercised"
    );
}
