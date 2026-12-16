//! A stand-in for `gw` that the agent runs. It records every call, so the
//! evaluation can count steps, and can pretend the server is unreachable for
//! the first few calls that need it, so recovery from an outage can be
//! measured. Everything else is passed to the real `gw` untouched.
//!
//! Environment: `GW_REAL` (the real gw), `GW_LOG` (a file to append one JSON
//! line per call to), `GW_OUTAGE` (how many network calls to fail first) and
//! `GW_STATE` (a directory for the outage counter).

use std::fs::OpenOptions;
use std::io::Write;
use std::process::{Command, ExitCode};

/// Commands that never need the server.
const LOCAL: &[&str] = &["status", "diff", "restore", "resolve", "schema", "skill"];

fn log(line: &serde_json::Value) {
    if let Ok(path) = std::env::var("GW_LOG")
        && let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path)
    {
        let _ = writeln!(f, "{line}");
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args
        .iter()
        .find(|a| !a.starts_with('-'))
        .cloned()
        .unwrap_or_default();
    let asks_for_help = args
        .iter()
        .any(|a| a == "--help" || a == "-h" || a == "--version" || a == "-V");
    let needs_network = !asks_for_help && !command.is_empty() && !LOCAL.contains(&command.as_str());

    if needs_network {
        let outage: u32 = std::env::var("GW_OUTAGE")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let state =
            std::path::PathBuf::from(std::env::var("GW_STATE").unwrap_or_else(|_| ".".into()))
                .join("outage-count");
        let seen: u32 = std::fs::read_to_string(&state)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        if seen < outage {
            let _ = std::fs::write(&state, (seen + 1).to_string());
            let message = "connection error: Connection refused (os error 61)";
            let next = "check the server address and that it is running, then try again";
            if args.iter().any(|a| a == "--json") {
                println!(
                    "{}",
                    serde_json::json!({"schema": 1, "error": {"kind": "unavailable", "exit_code": 4, "message": message, "next": next}})
                );
            } else {
                eprintln!("gw: {message}\n  next: {next}");
            }
            log(&serde_json::json!({"args": args, "exit": 4, "simulated_outage": true}));
            return ExitCode::from(4);
        }
    }

    let real = std::env::var("GW_REAL").expect("GW_REAL names the real gw");
    let status = Command::new(real)
        .args(&args)
        .status()
        .expect("the real gw can be run");
    let code = status.code().unwrap_or(1);
    log(&serde_json::json!({"args": args, "exit": code}));
    ExitCode::from(code as u8)
}
