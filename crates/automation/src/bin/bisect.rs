//! `graftwood-bisect --good REV --bad REV [--no-verify] -- COMMAND [ARG...]`
//!
//! Finds the first changeset on `--bad`'s first-parent line, after `--good`, at
//! which COMMAND starts failing. COMMAND runs once per step with `GW_REV` set
//! to the changeset to test, and says what it found by its exit status, as
//! `git bisect run` does: 0 for good, 125 to skip (cannot be tested), 1 to 124
//! and 126 or 127 for bad. Anything else (a signal, 128 and up) stops the
//! search. COMMAND is what checks the revision out (`gw checkout "$GW_REV"`)
//! and builds it, or does without one, if what it checks lives on the server.
//! Prints one JSON document. Settings come from `GW_SERVER`, `GW_REPO` and
//! `GW_TOKEN`.

use std::collections::HashMap;
use std::process::{Command, ExitCode};

use graftwood_automation::bisect::{BisectError, Options, Outcome, Verdict, bisect};
use graftwood_automation::{connect, resolve};
use serde_json::json;

fn usage(message: &str) -> ExitCode {
    eprintln!(
        "graftwood-bisect: {message}\n\nusage: graftwood-bisect --good REV --bad REV [--no-verify] -- COMMAND [ARG...]"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (mut good, mut bad, mut verify) = (None, None, true);
    let mut command = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--good" => good = args.next(),
            "--bad" => bad = args.next(),
            "--no-verify" => verify = false,
            "--" => {
                command = args.by_ref().collect();
                break;
            }
            other => return usage(&format!("unexpected argument {other:?}")),
        }
    }
    let (Some(good), Some(bad)) = (good, bad) else {
        return usage("--good and --bad are required");
    };
    if command.is_empty() {
        return usage("a COMMAND to run is required after --");
    }
    let env: HashMap<String, String> = std::env::vars().collect();
    let (mut client, repo) = match connect(&env) {
        Ok(c) => c,
        Err(e) => return usage(&e),
    };
    let (good, bad) = match (
        resolve(&mut client, &repo, &good),
        resolve(&mut client, &repo, &bad),
    ) {
        (Ok(g), Ok(b)) => (g, b),
        (Err(e), _) | (_, Err(e)) => return usage(&e),
    };

    let mut test = |id: &graftwood_core::ChangesetId| -> Result<Verdict, String> {
        let status = Command::new(&command[0])
            .args(&command[1..])
            .env("GW_REV", id.to_hex())
            .status()
            .map_err(|e| format!("cannot run {}: {e}", command[0]))?;
        match status.code() {
            Some(0) => Ok(Verdict::Good),
            Some(125) => Ok(Verdict::Skip),
            Some(c) if (1..=127).contains(&c) => Ok(Verdict::Bad),
            other => Err(format!(
                "{} ended with {other:?}, which stops the search",
                command[0]
            )),
        }
    };
    let options = Options {
        verify_ends: verify,
        ..Options::default()
    };
    match bisect(&mut client, &repo, &good, &bad, &options, &mut test) {
        Ok(Outcome::FirstBad { changeset, probes }) => {
            let detail = client.get_changeset(&repo, &changeset).ok().flatten();
            println!(
                "{}",
                json!({
                    "result": "first_bad",
                    "changeset": changeset.to_hex(),
                    "author": detail.as_ref().map(|c| c.author()),
                    "message": detail.as_ref().map(|c| c.message()),
                    "tests": probes,
                })
            );
            ExitCode::SUCCESS
        }
        Ok(Outcome::Ambiguous { candidates, probes }) => {
            println!(
                "{}",
                json!({
                    "result": "ambiguous",
                    "candidates": candidates.iter().map(|c| c.to_hex()).collect::<Vec<_>>(),
                    "tests": probes,
                })
            );
            ExitCode::from(1)
        }
        Err(BisectError::Client(e)) => {
            eprintln!("graftwood-bisect: {e}");
            ExitCode::from(if e.is_transient() { 4 } else { 1 })
        }
        Err(e) => {
            eprintln!("graftwood-bisect: {e}");
            ExitCode::from(1)
        }
    }
}
