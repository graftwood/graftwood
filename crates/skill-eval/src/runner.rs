//! Running scenarios and recording what happened.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::agents::{self, Agent};
use crate::results::Record;
use crate::sandbox::{Sandbox, locate};
use crate::scenarios::Scenario;

pub struct Options {
    /// Install the skill for the agent. Turning it off measures what the
    /// skill adds.
    pub skill: bool,
}

fn skill_hash() -> String {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../skills/gw");
    let mut text = String::new();
    for rel in [
        "SKILL.md",
        "references/concepts.md",
        "references/conflicts.md",
        "references/json.md",
        "references/recovery.md",
        "references/sparse-and-ignore.md",
        "references/workflow.md",
    ] {
        text.push_str(&std::fs::read_to_string(dir.join(rel)).unwrap_or_default());
    }
    graftwood_core::BlobId::of(text.as_bytes()).to_hex()[..16].to_owned()
}

/// Run one scenario with one agent in a fresh sandbox.
pub fn run_one(agent: &Agent, scenario: &Scenario, options: &Options) -> Record {
    let gw_real = locate("gw", "GW_BIN");
    let shim = locate("gw-shim", "GW_SHIM_BIN");
    let sandbox = Sandbox::new(&gw_real, &shim);
    (scenario.setup)(&sandbox);
    if options.skill && !agents::install_skill(&sandbox) {
        panic!("could not install the skill into the sandbox");
    }
    // Setup used the real gw directly, so the log starts empty. Make sure.
    let _ = std::fs::remove_file(&sandbox.log);
    let _ = std::fs::remove_file(sandbox.state.join("outage-count"));

    let (took, note) = agents::run(agent, &sandbox, scenario);
    let result = (scenario.check)(&sandbox);
    let steps = sandbox.calls().len() as u64;
    let success = result.is_ok();
    let mut why = result.err();
    if success && steps as usize > scenario.max_steps {
        // It worked, but wastefully. The step count carries the detail, and
        // this says so in words.
        why = Some(format!(
            "used {steps} calls, more than the {} a competent run needs",
            scenario.max_steps
        ));
    }
    Record {
        time: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs()),
        gw_version: env!("CARGO_PKG_VERSION").to_owned(),
        skill_hash: skill_hash(),
        skill: options.skill,
        agent: agent.label(),
        scenario: scenario.name.to_owned(),
        success,
        steps,
        seconds: took.as_secs_f64(),
        why: match (why, note.as_str()) {
            (why, "done") => why,
            (Some(why), note) => Some(format!("{why} ({note})")),
            (None, note) => Some(note.to_owned()),
        },
    }
}
