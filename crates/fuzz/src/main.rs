//! `graftwood-fuzz [--target NAME|all] [--seconds N] [--iterations N] [--seed N] [--save DIR]`
//!
//! Fuzzes the decoders, path handling and request handlers (ADR 0060). Exits
//! 1 if anything fails, printing each failing input in hex, and writing it to
//! `--save DIR` (put it in `crates/fuzz/corpus/<target>/` to make it a
//! regression test).

use std::process::ExitCode;
use std::time::{Duration, Instant};

use graftwood_fuzz::{ALL, Target, fuzz};

fn main() -> ExitCode {
    let mut targets: Vec<Target> = ALL.to_vec();
    let (mut seconds, mut iterations, mut seed) = (10u64, u64::MAX, 1u64);
    let mut save: Option<std::path::PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let value = |args: &mut dyn Iterator<Item = String>| args.next();
        match arg.as_str() {
            "--target" => match value(&mut args).as_deref() {
                Some("all") => targets = ALL.to_vec(),
                Some(name) => match Target::from_name(name) {
                    Some(t) => targets = vec![t],
                    None => {
                        eprintln!(
                            "unknown target {name:?}; the targets are {}",
                            ALL.map(Target::name).join(", ")
                        );
                        return ExitCode::from(2);
                    }
                },
                None => return usage(),
            },
            "--seconds" => match value(&mut args).and_then(|v| v.parse().ok()) {
                Some(n) => seconds = n,
                None => return usage(),
            },
            "--iterations" => match value(&mut args).and_then(|v| v.parse().ok()) {
                Some(n) => iterations = n,
                None => return usage(),
            },
            "--seed" => match value(&mut args).and_then(|v| v.parse().ok()) {
                Some(n) => seed = n,
                None => return usage(),
            },
            "--save" => match value(&mut args) {
                Some(dir) => save = Some(dir.into()),
                None => return usage(),
            },
            _ => return usage(),
        }
    }

    // The time is shared out evenly between the targets.
    let each = Duration::from_secs(seconds) / targets.len() as u32;
    let mut failed = false;
    for target in targets {
        let started = Instant::now();
        let found = fuzz(target, seed, iterations, Some(started + each));
        println!(
            "{:<10} {:>10} runs ({:>4.1}% valid) in {:>5.1}s: {}",
            target.name(),
            found.runs,
            100.0 * found.accepted as f64 / found.runs.max(1) as f64,
            started.elapsed().as_secs_f64(),
            if found.failures.is_empty() {
                "ok".to_owned()
            } else {
                format!("{} FAILURES", found.failures.len())
            }
        );
        if !found.failures.is_empty() {
            failed = true;
            println!("{}", found.describe());
            if let Some(dir) = &save {
                let _ = std::fs::create_dir_all(dir.join(target.name()));
                for (i, (_, data, _)) in found.failures.iter().enumerate() {
                    let path = dir.join(target.name()).join(format!("seed{seed}-{i}.bin"));
                    let _ = std::fs::write(&path, data);
                    println!("saved {}", path.display());
                }
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: graftwood-fuzz [--target NAME|all] [--seconds N] [--iterations N] [--seed N] [--save DIR]"
    );
    ExitCode::from(2)
}
