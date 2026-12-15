//! The evaluation harness, tested with agents whose behaviour is known.

use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

use graftwood_skill_eval::agents::Agent;
use graftwood_skill_eval::results::{self, Record};
use graftwood_skill_eval::runner::{Options, run_one};
use graftwood_skill_eval::sandbox::Sandbox;
use graftwood_skill_eval::scenarios;

/// The real `gw`, built if need be. (Cargo builds only this package's own
/// binaries for its tests.)
fn gw() -> PathBuf {
    static GW: OnceLock<PathBuf> = OnceLock::new();
    GW.get_or_init(|| {
        // `gw` is built beside this package's own binaries.
        let dir = PathBuf::from(env!("CARGO_BIN_EXE_gw-shim"))
            .parent()
            .unwrap()
            .to_owned();
        let path = dir.join("gw");
        if !path.exists() {
            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
            let status = Command::new(cargo)
                .args(["build", "-p", "graftwood-cli"])
                .status()
                .expect("cargo runs");
            assert!(status.success(), "could not build gw");
        }
        // The harness finds the programs through these.
        unsafe {
            std::env::set_var("GW_BIN", &path);
            std::env::set_var("GW_SHIM_BIN", env!("CARGO_BIN_EXE_gw-shim"));
        }
        path
    })
    .clone()
}

fn run(agent: &Agent, name: &str, skill: bool) -> Record {
    gw();
    run_one(
        agent,
        &scenarios::by_name(name).unwrap(),
        &Options { skill },
    )
}

const EXPECTED_STEPS: &[(&str, u64)] = &[
    ("land-a-change", 1),
    ("resolve-a-conflict", 3),
    ("recover-from-a-lost-connection", 3),
    ("undo-a-bad-landing", 3),
];

#[test]
fn the_reference_agent_succeeds_at_every_scenario_in_the_fewest_steps() {
    for (name, steps) in EXPECTED_STEPS {
        let r = run(&Agent::Scripted, name, true);
        assert!(r.success, "{name}: {:?}", r.why);
        assert_eq!(r.steps, *steps, "{name}");
        assert!(r.steps as usize <= scenarios::by_name(name).unwrap().max_steps);
        assert_eq!(r.agent, "scripted");
        assert!(r.skill && r.skill_hash.len() == 16);
    }
    assert_eq!(
        EXPECTED_STEPS.len(),
        scenarios::all().len(),
        "every scenario has an expectation"
    );
}

#[test]
fn an_agent_with_git_habits_fails_every_scenario() {
    for scenario in scenarios::all() {
        let r = run(&Agent::GitHabits, scenario.name, true);
        assert!(!r.success, "{} should fail", scenario.name);
        assert_eq!(r.steps, 0, "it never ran gw");
        assert!(r.why.is_some());
    }
}

#[test]
fn the_skill_is_installed_only_when_asked() {
    let sandbox_has_skill = |skill: bool| {
        // Run a scenario, then look in the (now gone) sandbox: instead check
        // by running the same preparation the runner does.
        let gw = gw();
        let sandbox = Sandbox::new(&gw, &PathBuf::from(env!("CARGO_BIN_EXE_gw-shim")));
        (scenarios::all()[0].setup)(&sandbox);
        if skill {
            assert!(graftwood_skill_eval::agents::install_skill(&sandbox));
        }
        sandbox.home.join(".claude/skills/gw/SKILL.md").exists()
    };
    assert!(sandbox_has_skill(true));
    assert!(!sandbox_has_skill(false));
    let r = run(&Agent::Scripted, "land-a-change", false);
    assert!(!r.skill);
}

#[test]
fn checks_reject_work_that_was_not_done_or_was_done_wrongly() {
    let gw = gw();
    let shim = PathBuf::from(env!("CARGO_BIN_EXE_gw-shim"));
    for scenario in scenarios::all() {
        let sandbox = Sandbox::new(&gw, &shim);
        (scenario.setup)(&sandbox);
        assert!(
            (scenario.check)(&sandbox).is_err(),
            "{}: doing nothing must not pass",
            scenario.name
        );
    }
    // Landing the right change plus something else is not the task.
    let scenario = scenarios::by_name("land-a-change").unwrap();
    let sandbox = Sandbox::new(&gw, &shim);
    (scenario.setup)(&sandbox);
    std::fs::write(
        sandbox.work.join("src/main.rs"),
        "fn main() {\n    println!(\"hello, world\");\n}\n",
    )
    .unwrap();
    std::fs::write(sandbox.work.join("README.md"), "changed too\n").unwrap();
    assert!(
        sandbox
            .gw(&sandbox.work, &["commit", "-m", "x", "--land"])
            .status
            .success()
    );
    assert!(
        (scenario.check)(&sandbox)
            .unwrap_err()
            .contains("other files")
    );

    // A landing with conflict markers in it fails the conflict scenario.
    let scenario = scenarios::by_name("resolve-a-conflict").unwrap();
    let sandbox = Sandbox::new(&gw, &shim);
    (scenario.setup)(&sandbox);
    sandbox.gw(&sandbox.work, &["update"]);
    assert!(
        sandbox
            .gw(&sandbox.work, &["resolve", "src/util.rs", "--ours"])
            .status
            .success()
    );
    sandbox.gw(&sandbox.work, &["commit", "-m", "just ours", "--land"]);
    let why = (scenario.check)(&sandbox).unwrap_err();
    assert!(
        why.contains("colleague") || why.contains("greeting"),
        "{why}"
    );
}

#[test]
fn the_outage_is_real_to_the_agent_and_counted() {
    let gw = gw();
    let shim = PathBuf::from(env!("CARGO_BIN_EXE_gw-shim"));
    let scenario = scenarios::by_name("recover-from-a-lost-connection").unwrap();
    let sandbox = Sandbox::new(&gw, &shim);
    (scenario.setup)(&sandbox);
    let attempt = || {
        let mut cmd = Command::new(sandbox.bin.join("gw"));
        cmd.env_clear()
            .current_dir(&sandbox.work)
            .args(["--json", "status"]);
        for (k, v) in sandbox.env(2) {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    };
    // `status` is local, so it is not affected, and `refs` needs the server.
    assert!(attempt().status.success());
    let refs = || {
        let mut cmd = Command::new(sandbox.bin.join("gw"));
        cmd.env_clear()
            .current_dir(&sandbox.work)
            .args(["--json", "refs"]);
        for (k, v) in sandbox.env(2) {
            cmd.env(k, v);
        }
        cmd.output().unwrap()
    };
    for _ in 0..2 {
        let out = refs();
        assert_eq!(out.status.code(), Some(4));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(v["error"]["kind"], "unavailable");
    }
    assert!(
        refs().status.success(),
        "after two failures the server is back"
    );
    let calls = sandbox.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|c| c["simulated_outage"] == true)
            .count(),
        2
    );
    assert_eq!(calls.len(), 4);
}

#[test]
fn the_command_line_runs_records_baselines_and_flags_regressions() {
    gw();
    let dir = tempfile::tempdir().unwrap();
    let results_file = dir.path().join("results.jsonl");
    let baseline = dir.path().join("baseline.json");
    let tool = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_gw-skill-eval"))
            .env("GW_BIN", gw())
            .env("GW_SHIM_BIN", env!("CARGO_BIN_EXE_gw-shim"))
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code().unwrap(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    };
    let results_arg = results_file.to_str().unwrap();
    let (code, out, err) = tool(&[
        "run",
        "--agent",
        "scripted",
        "--scenario",
        "land-a-change",
        "--scenario",
        "undo-a-bad-landing",
        "--results",
        results_arg,
    ]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("land-a-change") && out.contains("ok"), "{out}");
    assert_eq!(results::read(&results_file).unwrap().len(), 2);

    let (code, ..) = tool(&[
        "baseline",
        "--results",
        results_arg,
        "--out",
        baseline.to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
    let (code, out, _) = tool(&[
        "compare",
        "--results",
        results_arg,
        "--baseline",
        baseline.to_str().unwrap(),
    ]);
    assert_eq!((code, out.contains("no regressions")), (0, true), "{out}");

    // A bad agent's results against the good baseline are a regression.
    let bad = dir.path().join("bad.jsonl");
    tool(&[
        "run",
        "--agent",
        "git-habits",
        "--scenario",
        "land-a-change",
        "--results",
        bad.to_str().unwrap(),
    ]);
    let (code, out, _) = tool(&[
        "compare",
        "--results",
        bad.to_str().unwrap(),
        "--baseline",
        baseline.to_str().unwrap(),
    ]);
    // Different agent name, so it is not comparable: nothing is flagged.
    assert_eq!(code, 0, "{out}");
    // The same agent doing worse is flagged. Rewrite the good results as failures.
    let worse = dir.path().join("worse.jsonl");
    let mut records = results::read(&results_file).unwrap();
    for r in &mut records {
        r.success = false;
    }
    results::append(&worse, &records).unwrap();
    let (code, out, _) = tool(&[
        "compare",
        "--results",
        worse.to_str().unwrap(),
        "--baseline",
        baseline.to_str().unwrap(),
    ]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("REGRESSION") && out.contains("success fell"),
        "{out}"
    );

    // Bad arguments are usage errors.
    assert_eq!(tool(&["run", "--agent", "nobody"]).0, 2);
    assert_eq!(tool(&["run", "--scenario", "no-such"]).0, 2);
}

#[test]
fn a_real_agent_command_is_run_in_the_working_copy_with_the_task_and_a_time_limit() {
    // A "real agent" that does the task by hand, to test the plumbing.
    let shell = r#"printf 'fn main() {\n    println!("hello, world");\n}\n' > src/main.rs && gw commit -m "Say hello to the world" --land"#;
    let r = run(
        &Agent::Command {
            shell: shell.into(),
            timeout: std::time::Duration::from_secs(60),
        },
        "land-a-change",
        true,
    );
    assert!(r.success, "{:?}", r.why);
    assert_eq!(r.steps, 1);
    assert!(r.agent.starts_with("command:"));

    // It is given the task, and it can be stopped.
    let sees_task =
        r#"test -n "$PROMPT" && grep -q "hello, world" "$PROMPT_FILE" && head -c 20 > /dev/null"#;
    assert!(
        !run(
            &Agent::Command {
                shell: sees_task.into(),
                timeout: std::time::Duration::from_secs(60)
            },
            "land-a-change",
            true
        )
        .success,
        "seeing the task is not doing it"
    );
    let started = std::time::Instant::now();
    let slow = run(
        &Agent::Command {
            shell: "sleep 30".into(),
            timeout: std::time::Duration::from_secs(1),
        },
        "land-a-change",
        true,
    );
    assert!(!slow.success && started.elapsed() < std::time::Duration::from_secs(20));
    assert!(slow.why.unwrap().contains("stopped after"));
}
