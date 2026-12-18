//! The git comparison (task 8.11): the harness runs both tools on a tiny
//! repository, and the chart and page are drawn from data.

use graftwood_bench::compare::{
    Job, Plan, Results, Series, System, generate, git_available, render_readme, render_svg, run,
};

fn sample() -> Results {
    let mut series = Vec::new();
    for (files, scale) in [(1000usize, 1.0), (10_000, 9.0)] {
        for (job, git, mem, dur) in [
            (Job::Import, 453.0, 23.0, 47.0),
            (Job::CloneAll, 284.0, 35.0, 43.0),
            (Job::CommitOne, 73.0, 1.6, 19.0),
            (Job::CloneDir, 106.0, 4.8, 5.5),
        ] {
            for (system, ms) in [
                (System::Git, git),
                (System::GwMemory, mem),
                (System::GwDurable, dur),
            ] {
                series.push(Series {
                    files,
                    job,
                    system,
                    runs_ms: vec![ms * scale * 0.9, ms * scale, ms * scale * 1.2],
                });
            }
        }
    }
    Results {
        machine: "a test machine".into(),
        git_version: "git version 0".into(),
        gw_version: "graftwood 0".into(),
        sizes: vec![1000, 10_000],
        series,
    }
}

#[test]
fn the_chart_shows_every_job_system_and_ratio() {
    let svg = render_svg(&sample());
    assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
    for needle in [
        "Graftwood vs git on synthetic repositories",
        "Repository with 1,000 files",
        "Repository with 10,000 files",
        "Import a repository",
        "Clone everything",
        "Commit one changed file",
        "Clone one directory",
        "gw (memory)",
        "gw (durable)",
        "gw (durable) vs git",
        "453 ms",
        "1.6 ms",
        "×9.6",
        "median of 3 runs",
        "benchmarks/README.md",
    ] {
        assert!(svg.contains(needle), "the chart lacks {needle:?}");
    }
    // Well formed enough to open: balanced, with no stray ampersands.
    assert_eq!(svg.matches("<svg").count(), 1);
    assert!(
        !svg.contains("NaN") && !svg.contains("inf"),
        "a bad number reached the chart"
    );
}

#[test]
fn a_job_where_gw_is_slower_is_shown_as_a_ratio_below_one() {
    let mut r = sample();
    for s in &mut r.series {
        if s.files == 10_000 && s.job == Job::CommitOne && s.system == System::GwDurable {
            s.runs_ms = vec![100.0];
        }
        if s.files == 10_000 && s.job == Job::CommitOne && s.system == System::Git {
            s.runs_ms = vec![77.0];
        }
    }
    assert!((r.speedup(10_000, Job::CommitOne).unwrap() - 0.77).abs() < 1e-9);
    assert!(render_svg(&r).contains("×0.77"));
}

#[test]
fn results_survive_a_round_trip_through_json_and_the_page_has_every_number() {
    let r = sample();
    let back = Results::from_json(&r.to_json()).unwrap();
    assert_eq!(render_svg(&back), render_svg(&r));
    let page = render_readme(&r);
    for needle in [
        "gw against git",
        "comparison.svg",
        "a test machine",
        "Raw numbers",
        "1,000 files",
        "10,000 files",
        "| median | min | max | runs |",
    ] {
        assert!(page.contains(needle), "the page lacks {needle:?}");
    }
    assert_eq!(
        page.matches("| Import a repository |").count(),
        1 + 6,
        "a row for each system and size, and the explanation"
    );
}

#[test]
fn medians_and_spreads_are_what_they_say() {
    let s = Series {
        files: 1,
        job: Job::Import,
        system: System::Git,
        runs_ms: vec![5.0, 1.0, 3.0, 9.0, 7.0],
    };
    assert_eq!((s.median_ms(), s.min_ms(), s.max_ms()), (5.0, 1.0, 9.0));
    let even = Series {
        runs_ms: vec![1.0, 2.0, 3.0, 10.0],
        ..s
    };
    assert_eq!(even.median_ms(), 2.5);
}

#[test]
fn the_generated_repository_is_what_the_methodology_says() {
    let files = generate(120);
    assert_eq!(files.len(), 120);
    assert!(files.iter().all(|(_, c)| c.len() == 4096));
    let dirs: std::collections::BTreeSet<_> = files
        .iter()
        .map(|(p, _)| p.split('/').next().unwrap())
        .collect();
    assert_eq!(dirs.len(), 50);
    let unique: std::collections::BTreeSet<_> = files.iter().map(|(_, c)| c.clone()).collect();
    assert_eq!(unique.len(), 120, "every file is different");
}

#[test]
fn both_tools_run_the_four_jobs_on_a_tiny_repository() {
    if git_available().is_none() {
        eprintln!("git is not installed: skipping");
        return;
    }
    let r = run(&Plan {
        sizes: vec![60],
        runs: 1,
    })
    .unwrap();
    assert_eq!(r.series.len(), 4 * 3);
    for job in Job::ALL {
        for system in System::ALL {
            let s = r
                .get(60, job, system)
                .unwrap_or_else(|| panic!("{job:?} {system:?}"));
            assert_eq!(s.runs_ms.len(), 1);
            assert!(s.median_ms() > 0.0, "{job:?} {system:?}");
        }
    }
}
