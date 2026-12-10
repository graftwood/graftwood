//! Unit tests for the budgets.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use super::{BUDGETS, Budget, violations};
use crate::{Error, Measurement, Report, Scenario};

fn cell(backend: &'static str, scenario: Scenario, runs: &[u64]) -> Measurement {
    Measurement {
        backend,
        scenario,
        runs: runs.iter().copied().map(Duration::from_millis).collect(),
    }
}

fn report(measurements: Vec<Measurement>) -> Report {
    Report {
        fixture: "f".to_owned(),
        files: 1,
        measurements,
        sizes: Vec::new(),
    }
}

/// `report`, for a fixture of ten thousand files.
fn big(measurements: Vec<Measurement>) -> Report {
    Report {
        files: 10_000,
        ..report(measurements)
    }
}

/// A report where every budget is comfortably met.
fn healthy() -> Report {
    report(vec![
        cell("git", Scenario::Import, &[400]),
        cell("graftwood-durable", Scenario::Import, &[50]),
        cell("git", Scenario::FullClone, &[300]),
        cell("graftwood-durable", Scenario::FullClone, &[60]),
        cell("git", Scenario::SparseClone, &[100]),
        cell("graftwood-durable", Scenario::SparseClone, &[8]),
        cell("git", Scenario::CommitOneFile, &[30]),
        cell("graftwood-durable", Scenario::CommitOneFile, &[20]),
        cell("graftwood-durable", Scenario::ConcurrentCommits, &[90]),
    ])
}

#[test]
fn a_report_that_meets_every_budget_has_no_violations() {
    assert_eq!(
        violations(&healthy(), &BUDGETS).unwrap(),
        Vec::<String>::new()
    );
}

#[test]
fn a_cell_over_its_limit_is_named_with_both_numbers_and_the_ratio() {
    let mut slow = healthy();
    // Durable import takes as long as git: the segment store was lost.
    slow.measurements[1] = cell("graftwood-durable", Scenario::Import, &[390]);
    let over = violations(&slow, &BUDGETS).unwrap();
    assert_eq!(over.len(), 1, "{over:?}");
    assert!(over[0].contains("import"), "{}", over[0]);
    assert!(over[0].contains("390.0 ms"), "{}", over[0]);
    assert!(over[0].contains("400.0 ms"), "{}", over[0]);
    assert!(over[0].contains("0.97"), "{}", over[0]);
    assert!(over[0].contains("limit is 0.5"), "{}", over[0]);
}

#[test]
fn group_commit_is_guarded_by_eight_writers_costing_under_ten_commits() {
    let mut serial = healthy();
    serial.measurements[8] = cell("graftwood-durable", Scenario::ConcurrentCommits, &[210]);
    let over = violations(&serial, &BUDGETS).unwrap();
    assert_eq!(over.len(), 1, "{over:?}");
    assert!(over[0].contains("group commit"), "{}", over[0]);
}

#[test]
fn each_cell_is_its_fastest_run_so_one_slow_run_does_not_trip_a_budget() {
    let mut noisy = healthy();
    noisy.measurements[1] = cell("graftwood-durable", Scenario::Import, &[900, 50, 700]);
    assert_eq!(violations(&noisy, &BUDGETS).unwrap().len(), 0);
}

#[test]
fn a_budget_whose_cells_were_not_measured_or_whose_denominator_is_zero_is_skipped() {
    let only_git = report(vec![cell("git", Scenario::Import, &[400])]);
    assert_eq!(violations(&only_git, &BUDGETS).unwrap().len(), 0);
    let zero = report(vec![
        cell("git", Scenario::Import, &[0]),
        cell("graftwood-durable", Scenario::Import, &[5]),
    ]);
    assert_eq!(violations(&zero, &BUDGETS).unwrap().len(), 0);
}

#[test]
fn a_measurement_without_runs_is_an_error() {
    let empty = report(vec![
        cell("git", Scenario::Import, &[]),
        cell("graftwood-durable", Scenario::Import, &[5]),
    ]);
    assert!(matches!(violations(&empty, &BUDGETS), Err(Error::ZeroRuns)));
}

#[test]
fn the_budgets_are_the_ones_the_module_documents() {
    assert_eq!(BUDGETS.len(), 8);
    assert!(BUDGETS.iter().all(|b: &Budget| b.limit > 0.0));
    assert!(BUDGETS.iter().all(|b| b.backend == "graftwood-durable"));
}

/// The cells the two watched budgets compare, with the watched ones given.
fn journal_cells(watched_commit: u64, watched_status: u64) -> Report {
    big(vec![
        cell("graftwood-durable", Scenario::CommitOneFile, &[30]),
        cell(
            "graftwood-durable",
            Scenario::CommitOneFileWatched,
            &[watched_commit],
        ),
        cell("graftwood-durable", Scenario::Status, &[10]),
        cell(
            "graftwood-durable",
            Scenario::StatusWatched,
            &[watched_status],
        ),
    ])
}

#[test]
fn a_watched_commit_or_status_must_cost_at_most_half_of_an_unwatched_one() {
    assert_eq!(
        violations(&journal_cells(14, 5), &BUDGETS).unwrap().len(),
        0
    );

    let slow_commit = violations(&journal_cells(16, 5), &BUDGETS).unwrap();
    assert_eq!(slow_commit.len(), 1, "{slow_commit:?}");
    assert!(
        slow_commit[0].contains("watched commit"),
        "{}",
        slow_commit[0]
    );

    let slow_status = violations(&journal_cells(14, 6), &BUDGETS).unwrap();
    assert_eq!(slow_status.len(), 1, "{slow_status:?}");
    assert!(
        slow_status[0].contains("watched status"),
        "{}",
        slow_status[0]
    );
}

#[test]
fn the_journal_budgets_do_not_apply_to_a_small_fixture() {
    // On a thousand files the walk is cheaper than the daemon's round trips.
    let mut small = journal_cells(40, 40);
    small.files = 1_000;
    assert_eq!(violations(&small, &BUDGETS).unwrap().len(), 0);
}

#[test]
fn a_git_export_must_stay_within_eight_times_git_fast_import() {
    let export = |graftwood: u64| {
        big(vec![
            cell("git", Scenario::GitExport, &[100]),
            cell("graftwood-durable", Scenario::GitExport, &[graftwood]),
        ])
    };
    assert_eq!(violations(&export(300), &BUDGETS).unwrap().len(), 0);
    assert_eq!(
        violations(&export(800), &BUDGETS).unwrap().len(),
        0,
        "at the limit"
    );
    let slow = violations(&export(900), &BUDGETS).unwrap();
    assert_eq!(slow.len(), 1);
    assert!(slow[0].contains("git export"), "{}", slow[0]);
    let small = report(vec![
        cell("git", Scenario::GitExport, &[100]),
        cell("graftwood-durable", Scenario::GitExport, &[900]),
    ]);
    assert_eq!(
        violations(&small, &BUDGETS).unwrap().len(),
        0,
        "a tiny fixture is dominated by fixed costs"
    );
}

mod confirmation {
    //! A budget over its limit is measured again, and fails only if it is still over.

    use std::cell::Cell;

    use super::*;
    use crate::check::confirmed;

    /// Durable import 220 ms against git's 400: a ratio of 0.55, over the 0.5 limit.
    fn slow() -> Report {
        big(vec![
            cell("git", Scenario::Import, &[400, 410]),
            cell("graftwood-durable", Scenario::Import, &[220, 230]),
        ])
    }

    #[test]
    fn a_budget_that_is_met_is_never_measured_again() {
        let mut report = big(vec![
            cell("git", Scenario::Import, &[400]),
            cell("graftwood-durable", Scenario::Import, &[50]),
        ]);
        let calls = Cell::new(0);
        let over = confirmed(&mut report, &BUDGETS, 3, |_, _| {
            calls.set(calls.get() + 1);
            Ok(Duration::from_millis(1))
        })
        .unwrap();
        assert_eq!(over, Vec::<String>::new());
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn a_noisy_first_measurement_passes_once_the_repeat_is_quick() {
        let mut report = slow();
        let over = confirmed(&mut report, &BUDGETS, 3, |scenario, backend| {
            // Graftwood's repeat is the 50 ms it really is; git's is as before.
            Ok(Duration::from_millis(match (scenario, backend) {
                (_, "graftwood-durable") => 50,
                _ => 400,
            }))
        })
        .unwrap();
        assert_eq!(over, Vec::<String>::new());
        let import = report
            .measurements
            .iter()
            .find(|m| m.backend == "graftwood-durable")
            .unwrap();
        assert_eq!(
            import.runs.len(),
            5,
            "three more runs were added to the two"
        );
    }

    #[test]
    fn a_real_regression_is_slow_on_every_repeat_and_still_fails() {
        let mut report = slow();
        let over = confirmed(&mut report, &BUDGETS, 3, |scenario, backend| {
            let _ = scenario;
            Ok(Duration::from_millis(if backend == "git" {
                400
            } else {
                230
            }))
        })
        .unwrap();
        assert_eq!(over.len(), 1);
        assert!(
            over[0].contains("durable import is not slower than half of git"),
            "{over:?}"
        );
    }

    #[test]
    fn only_the_budgets_that_were_over_are_measured_and_a_failing_measurement_is_an_error() {
        let mut report = slow();
        let seen = std::cell::RefCell::new(Vec::new());
        confirmed(&mut report, &BUDGETS, 1, |scenario, backend| {
            seen.borrow_mut().push((scenario, backend));
            Ok(Duration::from_millis(100))
        })
        .unwrap();
        assert_eq!(
            *seen.borrow(),
            [
                (Scenario::Import, "graftwood-durable"),
                (Scenario::Import, "git"),
            ],
            "the two cells of the one budget, and no others"
        );
        let mut report = slow();
        let error = confirmed(&mut report, &BUDGETS, 1, |_, _| Err(Error::ZeroRuns)).unwrap_err();
        assert!(matches!(error, Error::ZeroRuns));
    }
}
