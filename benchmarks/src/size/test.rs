//! Tests for the `CommitSize` series, its percentiles, and its report.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{COMMITS, SizeMeasurement, change_counts, edits, percentile};
use crate::{Fixture, FixtureShape, Report};

fn fixture(files_per_directory: usize) -> Fixture {
    Fixture::generate(
        FixtureShape {
            directories: 4,
            files_per_directory,
            file_bytes: 64,
        },
        3,
    )
}

#[test]
fn the_series_grows_from_one_file_and_is_capped_by_the_fixture() {
    let counts = change_counts(1_000);
    assert_eq!(counts.len(), COMMITS);
    assert_eq!(counts[..5], [1, 1, 2, 3, 5]);
    assert_eq!(counts[COMMITS - 1], 144);
    assert_eq!(change_counts(8), [1, 1, 2, 3, 5, 8, 8, 8, 8, 8, 8, 8]);
    assert!(
        change_counts(0).iter().all(|count| *count == 1),
        "never zero"
    );
}

#[test]
fn the_edits_are_the_same_on_two_calls_and_a_one_line_change_is_smaller_than_a_wide_one() {
    let fixture = fixture(40);
    assert_eq!(edits(&fixture, 6), edits(&fixture, 6));
    assert_ne!(edits(&fixture, 6), edits(&fixture, 7));
    assert_eq!(edits(&fixture, 0).len(), 1);
    assert_eq!(edits(&fixture, 11).len(), 144.min(fixture.files().len()));
    let total = |index| {
        edits(&fixture, index)
            .iter()
            .map(|(_, bytes)| bytes.len())
            .sum::<usize>()
    };
    assert!(
        total(0) < total(11),
        "a one-file change is smaller than a hundred-file one"
    );
    let empty = Fixture::generate(
        FixtureShape {
            directories: 0,
            files_per_directory: 0,
            file_bytes: 1,
        },
        1,
    );
    assert_eq!(edits(&empty, 0), []);
}

#[test]
fn percentiles_use_the_nearest_rank_and_the_median_is_the_lower_middle() {
    assert_eq!(percentile(&[], 50), None);
    assert_eq!(percentile(&[7], 99), Some(7));
    // The lower middle of an even count, as the timing medians and the chart use.
    assert_eq!(percentile(&[4, 1, 3, 2], 50), Some(2));
    assert_eq!(percentile(&[5, 1, 4, 2, 3], 50), Some(3));
    let hundred: Vec<u64> = (1..=100).collect();
    assert_eq!(percentile(&hundred, 90), Some(90));
    assert_eq!(percentile(&hundred, 99), Some(99));
    assert_eq!(percentile(&hundred, 100), Some(100));
    let twelve: Vec<u64> = (1..=12).collect();
    assert_eq!(percentile(&twelve, 90), Some(11));
    assert_eq!(percentile(&twelve, 99), Some(12));
}

#[test]
fn a_size_measurement_reports_its_three_percentiles() {
    let size = SizeMeasurement {
        backend: "git",
        bytes: vec![30, 10, 20],
    };
    assert_eq!(
        (size.median(), size.p90(), size.p99()),
        (Some(20), Some(30), Some(30))
    );
}

#[test]
fn the_report_lists_sizes_in_its_table_and_its_json_and_the_chart_ignores_them() {
    let mut report = Report {
        fixture: "f".to_owned(),
        files: 8,
        measurements: Vec::new(),
        sizes: vec![
            SizeMeasurement {
                backend: "git",
                bytes: vec![100, 200, 300],
            },
            SizeMeasurement {
                backend: "graftwood",
                bytes: vec![10, 20, 30],
            },
        ],
    };
    let table = report.to_size_markdown();
    assert_eq!(
        table,
        "| Commit size (bytes sent) | median | p90 | p99 |\n| --- | ---: | ---: | ---: |\n| git | 200 | 300 | 300 |\n| graftwood | 20 | 30 | 30 |\n"
    );
    let json: serde_json::Value = serde_json::from_str(&report.to_json()).unwrap();
    assert_eq!(json["commit_sizes"][0]["p90"], 300);
    assert_eq!(
        json["commit_sizes"][1]["bytes"],
        serde_json::json!([10, 20, 30])
    );
    // The chart reads only `files` and `measurements`: sizes change nothing about it.
    let with = crate::chart::Panel::from_json(&report.to_json()).unwrap();
    report.sizes.clear();
    let without = crate::chart::Panel::from_json(&report.to_json()).unwrap();
    assert_eq!(with, without);
    assert_eq!(report.to_size_markdown(), "");
}
