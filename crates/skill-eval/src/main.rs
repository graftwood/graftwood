//! `gw-skill-eval`: run agents on scenarios, keep the results, and flag
//! regressions.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use graftwood_skill_eval::agents::Agent;
use graftwood_skill_eval::results::{self, Record};
use graftwood_skill_eval::runner::{Options, run_one};
use graftwood_skill_eval::scenarios;

#[derive(Parser)]
#[command(
    name = "gw-skill-eval",
    about = "Measure whether the gw skill lets an agent do the job"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run scenarios with an agent and append the results to a file.
    Run {
        /// `scripted` (the reference), `git-habits` (a control that must fail),
        /// or leave unset and give --agent-cmd.
        #[arg(long, default_value = "scripted")]
        agent: String,
        /// A shell command that is a real agent. It is given the task in
        /// $PROMPT, in the file $PROMPT_FILE and on stdin, and runs inside a
        /// working copy.
        #[arg(long)]
        agent_cmd: Option<String>,
        /// Seconds to let a real agent work on one scenario.
        #[arg(long, default_value_t = 900)]
        timeout: u64,
        /// Only these scenarios (repeatable).
        #[arg(long = "scenario")]
        scenarios: Vec<String>,
        /// Do not install the skill, to measure what it adds.
        #[arg(long)]
        no_skill: bool,
        /// Runs of each scenario.
        #[arg(long, default_value_t = 1)]
        repeat: u32,
        #[arg(long, default_value = "eval/results.jsonl")]
        results: PathBuf,
    },
    /// Write a baseline from results.
    Baseline {
        #[arg(long, default_value = "eval/results.jsonl")]
        results: PathBuf,
        #[arg(long, default_value = "eval/baseline.json")]
        out: PathBuf,
    },
    /// Compare results with a baseline. Exits 1 if anything got worse.
    Compare {
        #[arg(long, default_value = "eval/results.jsonl")]
        results: PathBuf,
        #[arg(long, default_value = "eval/baseline.json")]
        baseline: PathBuf,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Run {
            agent,
            agent_cmd,
            timeout,
            scenarios: names,
            no_skill,
            repeat,
            results: path,
        } => {
            let agent = match (agent_cmd, agent.as_str()) {
                (Some(shell), _) => Agent::Command {
                    shell,
                    timeout: Duration::from_secs(timeout),
                },
                (None, "scripted") => Agent::Scripted,
                (None, "git-habits") => Agent::GitHabits,
                (None, other) => {
                    eprintln!("unknown agent {other:?}: use scripted, git-habits, or --agent-cmd");
                    return ExitCode::from(2);
                }
            };
            let chosen: Vec<_> = if names.is_empty() {
                scenarios::all()
            } else {
                let mut v = Vec::new();
                for n in &names {
                    match scenarios::by_name(n) {
                        Some(s) => v.push(s),
                        None => {
                            eprintln!("no scenario {n:?}");
                            return ExitCode::from(2);
                        }
                    }
                }
                v
            };
            let mut records: Vec<Record> = Vec::new();
            for scenario in &chosen {
                for _ in 0..repeat {
                    let r = run_one(&agent, scenario, &Options { skill: !no_skill });
                    println!(
                        "{:<34} {:<8} {:>3} steps {:>7.1}s  {}",
                        r.scenario,
                        if r.success { "ok" } else { "FAILED" },
                        r.steps,
                        r.seconds,
                        r.why.as_deref().unwrap_or("")
                    );
                    records.push(r);
                }
            }
            if let Err(e) = results::append(&path, &records) {
                eprintln!("could not write {}: {e}", path.display());
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        Command::Baseline { results: path, out } => {
            let records = match results::read(&path) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("cannot read {}: {e}", path.display());
                    return ExitCode::FAILURE;
                }
            };
            let json = results::summaries_to_json(&results::summarize(&records));
            if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
                let _ = std::fs::create_dir_all(parent);
            }
            match std::fs::write(
                &out,
                serde_json::to_string_pretty(&json).expect("JSON prints") + "\n",
            ) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("cannot write {}: {e}", out.display());
                    ExitCode::FAILURE
                }
            }
        }
        Command::Compare {
            results: path,
            baseline,
        } => {
            let read = |p: &PathBuf| {
                std::fs::read_to_string(p).map_err(|e| format!("cannot read {}: {e}", p.display()))
            };
            let current = match results::read(&path) {
                Ok(r) => results::summarize(&r),
                Err(e) => {
                    eprintln!("cannot read {}: {e}", path.display());
                    return ExitCode::FAILURE;
                }
            };
            let base = match read(&baseline)
                .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
            {
                Ok(v) => results::summaries_from_json(&v),
                Err(e) => {
                    eprintln!("{e}");
                    return ExitCode::FAILURE;
                }
            };
            let found = results::regressions(&base, &current);
            for line in &found {
                println!("REGRESSION {line}");
            }
            if found.is_empty() {
                println!("no regressions against {} entries", base.len());
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
