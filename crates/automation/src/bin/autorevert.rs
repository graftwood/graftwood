//! `graftwood-autorevert --target CHANGESET [--branch main] [--message TEXT] [--dry-run]`
//!
//! Reverts a change that is already on a branch and lands the revert on it, all
//! on the server, so a CI job that finds the change broke the branch can undo
//! it without a checkout. Prints one JSON document; exits 0 if the revert was
//! made, 1 if it could not be (a conflict, nothing to undo, the change not on
//! the branch), 2 for a usage error and 4 if the server is unreachable.
//! Settings come from `GW_SERVER`, `GW_REPO`, `GW_TOKEN` and `GW_AUTHOR`.

use std::collections::HashMap;
use std::process::ExitCode;

use graftwood_automation::autorevert::{Options, Outcome, autorevert};
use graftwood_automation::{connect, resolve};
use graftwood_core::RefName;
use serde_json::json;

fn usage(message: &str) -> ExitCode {
    eprintln!(
        "graftwood-autorevert: {message}\n\nusage: graftwood-autorevert --target CHANGESET [--branch main] [--message TEXT] [--dry-run]"
    );
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let (mut target, mut branch, mut message, mut dry_run) = (None, "main".to_owned(), None, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--target" => target = args.next(),
            "--branch" => match args.next() {
                Some(b) => branch = b,
                None => return usage("--branch needs a ref name"),
            },
            "--message" => message = args.next(),
            "--dry-run" => dry_run = true,
            other => return usage(&format!("unexpected argument {other:?}")),
        }
    }
    let Some(target) = target else {
        return usage("--target is required");
    };
    let Ok(branch_ref) = RefName::new(&branch) else {
        return usage(&format!("{branch:?} is not a ref name"));
    };
    let env: HashMap<String, String> = std::env::vars().collect();
    let (mut client, repo) = match connect(&env) {
        Ok(c) => c,
        Err(e) => return usage(&e),
    };
    let target = match resolve(&mut client, &repo, &target) {
        Ok(t) => t,
        Err(e) => return usage(&e),
    };
    let author = env
        .get("GW_AUTHOR")
        .cloned()
        .unwrap_or_else(|| "graftwood-autorevert".to_owned());
    let options = Options {
        branch: branch_ref,
        author,
        message,
        dry_run,
        timestamp_secs: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
    };
    let (document, code) = match autorevert(&mut client, &repo, &target, &options) {
        Ok(Outcome::Reverted { revert, landed }) => (
            json!({
                "result": if landed.is_some() { "reverted" } else { "dry_run" },
                "revert": revert.to_hex(),
                "landed": landed.map(|l| l.to_hex()),
            }),
            0,
        ),
        Ok(Outcome::NothingToRevert) => (json!({"result": "nothing_to_revert"}), 1),
        Ok(Outcome::NotOnBranch) => (json!({"result": "not_on_branch", "branch": branch}), 1),
        Ok(Outcome::Conflicts(paths)) => (json!({"result": "conflicts", "paths": paths}), 1),
        Ok(Outcome::LandConflicts(paths)) => {
            (json!({"result": "land_conflicts", "paths": paths}), 1)
        }
        Ok(Outcome::Contended) => (json!({"result": "contended"}), 4),
        Err(e) => {
            eprintln!("graftwood-autorevert: {e}");
            return ExitCode::from(if e.is_transient() { 4 } else { 1 });
        }
    };
    println!("{document}");
    ExitCode::from(code)
}
