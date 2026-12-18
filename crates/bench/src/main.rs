//! `graftwood-bench [merge|checkout|hit-rate|all] [options]`
//!
//! Builds a server, cache and daemon in this process on durable stores and
//! drives them against the scale targets (ADR 0061, `docs/benchmarks.md`).
//! Build with `--release` for numbers worth reading.

use std::process::ExitCode;
use std::time::Duration;

use graftwood_bench::{Fleet, checkout, hit_rate, merge_rate, soak};
use serde_json::{Value, json};

const USAGE: &str = "usage: graftwood-bench [merge|checkout|hit-rate|soak|all] [options]

OPTIONS:
    --seconds N       How long each timed run lasts (default 10)
    --files N         Files in the repository checked out (default 5000)
    --dirs N          Directories they are spread over (default 200)
    --file-bytes N    About how big each file is (default 4096)
    --writers N       Concurrent writers for the merge rate (default 16)
    --jobs N          Concurrent checkouts for the throughput run (default 8)
    --warm N          Warm single checkouts to time (default 10)
    --ci-jobs N       Checkouts in the hit-rate run (default 200)
    --nodes N         Daemons (nodes) in the hit-rate fleet (default 8)
    --json            Print one JSON document instead of a table";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let mut what = "all".to_owned();
    let (mut seconds, mut files, mut dirs, mut file_bytes) =
        (10u64, 5000usize, 200usize, 4096usize);
    let (mut writers, mut jobs, mut warm, mut ci_jobs, mut nodes) =
        (16usize, 8usize, 10usize, 200usize, 8usize);
    let mut as_json = false;
    while let Some(arg) = args.next() {
        let mut number = |name: &str| -> Option<u64> {
            let v = args.next().and_then(|v| v.parse().ok());
            if v.is_none() {
                eprintln!("{name} needs a number");
            }
            v
        };
        match arg.as_str() {
            "merge" | "checkout" | "hit-rate" | "soak" | "all" => what = arg,
            "--json" => as_json = true,
            "--seconds" => match number("--seconds") {
                Some(n) => seconds = n,
                None => return ExitCode::from(2),
            },
            "--files" => match number("--files") {
                Some(n) => files = n as usize,
                None => return ExitCode::from(2),
            },
            "--dirs" => match number("--dirs") {
                Some(n) => dirs = n as usize,
                None => return ExitCode::from(2),
            },
            "--file-bytes" => match number("--file-bytes") {
                Some(n) => file_bytes = n as usize,
                None => return ExitCode::from(2),
            },
            "--writers" => match number("--writers") {
                Some(n) => writers = n as usize,
                None => return ExitCode::from(2),
            },
            "--jobs" => match number("--jobs") {
                Some(n) => jobs = n as usize,
                None => return ExitCode::from(2),
            },
            "--warm" => match number("--warm") {
                Some(n) => warm = n as usize,
                None => return ExitCode::from(2),
            },
            "--ci-jobs" => match number("--ci-jobs") {
                Some(n) => ci_jobs = n as usize,
                None => return ExitCode::from(2),
            },
            "--nodes" => match number("--nodes") {
                Some(n) => nodes = (n as usize).max(1),
                None => return ExitCode::from(2),
            },
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unexpected argument {other:?}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    // `all` is the three target measurements; the soak is run by name.
    let run = |name: &str| what == name || (what == "all" && name != "soak");
    let duration = Duration::from_secs(seconds);

    let fleet = Fleet::start_with(nodes);
    let mut result = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "repository": { "files": files, "directories": dirs, "file_bytes": file_bytes },
    });
    let tip = fleet.populate(files, dirs, file_bytes);
    let mut ok = true;

    // Checkout first and hit rate next, on the repository as populated; the
    // merge run changes it.
    if run("checkout") {
        let r = checkout(&fleet, &tip, warm, jobs, duration);
        result["checkout"] = r.json();
        if !as_json {
            println!(
                "checkout   {} files: cold {:.0} ms, warm p50 {:.0} ms p95 {:.0} ms; {} at once: {:.1}/s ({:.0} daemons for the target)",
                r.files,
                r.cold.as_secs_f64() * 1000.0,
                r.warm.percentile_ms(50.0),
                r.warm.percentile_ms(95.0),
                r.jobs,
                r.per_second(),
                (graftwood_bench::targets::checkouts_per_second()
                    / r.per_second().max(f64::EPSILON))
                .ceil(),
            );
        }
    }
    if run("hit-rate") {
        let r = hit_rate(&fleet, ci_jobs, 10);
        ok &= r.daemon_rate() >= graftwood_bench::targets::HIT_RATE;
        result["hit_rate"] = r.json();
        if !as_json {
            println!(
                "hit rate   daemon {:.2}%, cache {:.2}% (at most {:.1}% with {} nodes) over {} checkouts (target {:.0}%)",
                100.0 * r.daemon_rate(),
                100.0 * r.cache_rate(),
                100.0 * r.cache_ceiling(),
                r.nodes,
                r.checkouts,
                100.0 * graftwood_bench::targets::HIT_RATE,
            );
        }
    }
    if run("merge") {
        let r = merge_rate(&fleet, writers, duration);
        ok &= r.failed == 0 && r.per_second() >= graftwood_bench::targets::merges_per_second();
        result["merge"] = r.json();
        if !as_json {
            println!(
                "merge      {} writers: {:.1}/s ({:.0}x the target of {:.2}/s), p50 {:.0} ms p95 {:.0} ms p99 {:.0} ms, {} rebased, {} retried, {} failed",
                r.writers,
                r.per_second(),
                r.per_second() / graftwood_bench::targets::merges_per_second(),
                graftwood_bench::targets::merges_per_second(),
                r.latency.percentile_ms(50.0),
                r.latency.percentile_ms(95.0),
                r.latency.percentile_ms(99.0),
                r.rebased,
                r.retried,
                r.failed,
            );
        }
    }
    if run("soak") {
        let r = soak(&fleet, duration, writers.min(4), jobs.min(4), || {});
        let problems = r.problems();
        ok &= problems.is_empty();
        result["soak"] = r.json();
        result["soak"]["problems"] = json!(problems);
        if !as_json {
            println!(
                "soak       {:.0}s: {} landed, {} checkouts, {} errors; landing p95 {:.0} -> {:.0} ms; memory {} -> {} MB; descriptors {} -> {}: {}",
                r.seconds,
                r.landed,
                r.checkouts,
                r.errors,
                r.landing_p95_first_quarter_ms,
                r.landing_p95_last_quarter_ms,
                r.rss_mid_kb / 1024,
                r.rss_end_kb / 1024,
                r.fds_mid,
                r.fds_end,
                if problems.is_empty() {
                    "healthy".to_owned()
                } else {
                    problems.join("; ")
                },
            );
        }
    }
    result["meets_targets"] = Value::Bool(ok);
    if as_json {
        println!("{}", serde_json::to_string_pretty(&result).expect("JSON"));
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
