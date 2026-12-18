//! `graftwood-compare [--out DIR] [--sizes 1000,10000] [--runs N] [--render-only]`
//!
//! Measures `gw` against `git` on synthetic repositories and writes
//! `results.json`, `comparison.svg` and `README.md` to DIR (default
//! `benchmarks`). `--render-only` redraws the chart and the page from an
//! existing `results.json`. See ADR 0064.

use std::path::PathBuf;
use std::process::ExitCode;

use graftwood_bench::compare::{Plan, Results, render_readme, render_svg, run};

const USAGE: &str =
    "usage: graftwood-compare [--out DIR] [--sizes 1000,10000] [--runs N] [--render-only]";

fn main() -> ExitCode {
    let mut out = PathBuf::from("benchmarks");
    let mut sizes = vec![1000usize, 10_000];
    let mut runs = 5usize;
    let mut render_only = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => match args.next() {
                Some(v) => out = v.into(),
                None => return usage(),
            },
            "--sizes" => match args.next().map(|v| {
                v.split(',')
                    .map(str::parse)
                    .collect::<Result<Vec<usize>, _>>()
            }) {
                Some(Ok(v)) if !v.is_empty() => sizes = v,
                _ => return usage(),
            },
            "--runs" => match args.next().and_then(|v| v.parse().ok()) {
                Some(n) if n > 0 => runs = n,
                _ => return usage(),
            },
            "--render-only" => render_only = true,
            _ => return usage(),
        }
    }
    let json_path = out.join("results.json");
    let results = if render_only {
        let text = match std::fs::read_to_string(&json_path) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("cannot read {}: {e}", json_path.display());
                return ExitCode::FAILURE;
            }
        };
        match serde_json::from_str(&text)
            .map_err(|e| e.to_string())
            .and_then(|v| Results::from_json(&v))
        {
            Ok(r) => r,
            Err(e) => {
                eprintln!("{}: {e}", json_path.display());
                return ExitCode::FAILURE;
            }
        }
    } else {
        match run(&Plan { sizes, runs }) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("graftwood-compare: {e}");
                return ExitCode::FAILURE;
            }
        }
    };
    if let Err(e) = std::fs::create_dir_all(&out)
        .and_then(|()| {
            std::fs::write(
                &json_path,
                serde_json::to_string_pretty(&results.to_json()).unwrap() + "\n",
            )
        })
        .and_then(|()| std::fs::write(out.join("comparison.svg"), render_svg(&results)))
        .and_then(|()| std::fs::write(out.join("README.md"), render_readme(&results)))
    {
        eprintln!("cannot write to {}: {e}", out.display());
        return ExitCode::FAILURE;
    }
    println!(
        "wrote {}/{{results.json, comparison.svg, README.md}}",
        out.display()
    );
    ExitCode::SUCCESS
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}
