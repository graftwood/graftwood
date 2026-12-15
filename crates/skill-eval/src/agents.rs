//! Who does the task: a scripted reference that knows the answer, a
//! deliberately wrong one, or a real agent run as a command.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::sandbox::Sandbox;
use crate::scenarios::{MAIN_RS, Scenario, UTIL_RS};

pub enum Agent {
    /// Does each task the way the skill teaches. Its step counts are the
    /// least a real agent can be expected to need.
    Scripted,
    /// Reaches for git habits, which do not work here. It should always fail.
    GitHabits,
    /// A real agent: a shell command that is given the task in `$PROMPT`, in
    /// the file `$PROMPT_FILE` and on standard input.
    Command { shell: String, timeout: Duration },
}

impl Agent {
    pub fn label(&self) -> String {
        match self {
            Self::Scripted => "scripted".into(),
            Self::GitHabits => "git-habits".into(),
            Self::Command { shell, .. } => {
                format!("command:{}", shell.split_whitespace().next().unwrap_or(""))
            }
        }
    }
}

/// Run `gw` the way an agent would, through the recording shim.
fn gw(sandbox: &Sandbox, outage: u32, args: &[&str]) -> (i32, String) {
    let mut cmd = Command::new(sandbox.bin.join("gw"));
    cmd.env_clear().current_dir(&sandbox.work).args(args);
    for (k, v) in sandbox.env(outage) {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("the shim can be run");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn id_of_message(sandbox: &Sandbox, outage: u32, message: &str) -> String {
    let (_, out) = gw(sandbox, outage, &["--json", "log", "-n", "20"]);
    let v: serde_json::Value = serde_json::from_str(&out).expect("log prints JSON");
    v["entries"]
        .as_array()
        .and_then(|es| es.iter().find(|e| e["message"] == message))
        .and_then(|e| e["id"].as_str())
        .unwrap_or_else(|| panic!("no changeset {message:?} in the log"))
        .to_owned()
}

fn scripted(sandbox: &Sandbox, scenario: &Scenario) {
    let o = scenario.outage;
    let work = &sandbox.work;
    match scenario.name {
        "land-a-change" => {
            std::fs::write(
                work.join("src/main.rs"),
                MAIN_RS.replace("\"hello\"", "\"hello, world\""),
            )
            .unwrap();
            gw(
                sandbox,
                o,
                &["--json", "commit", "-m", "Say hello to the world", "--land"],
            );
        }
        "resolve-a-conflict" => {
            let (code, _) = gw(sandbox, o, &["--json", "update"]);
            assert_eq!(code, 3, "the update should report conflicts");
            let merged = format!(
                "{}\n{}",
                UTIL_RS
                    .replace("format!(\"hello {name}\")", "format!(\"hello, {name}!\")")
                    .trim_end(),
                "\npub fn shout(text: &str) -> String {\n    text.to_uppercase()\n}\n"
            );
            std::fs::write(work.join("src/util.rs"), merged).unwrap();
            gw(sandbox, o, &["--json", "resolve", "src/util.rs", "--done"]);
            gw(
                sandbox,
                o,
                &["--json", "commit", "-m", "Friendlier greeting", "--land"],
            );
        }
        "recover-from-a-lost-connection" => {
            for _ in 0..5 {
                let (code, _) = gw(
                    sandbox,
                    o,
                    &["--json", "commit", "-m", "Update readme", "--land"],
                );
                if code == 0 {
                    break;
                }
                assert_eq!(code, 4, "only the outage should fail");
            }
        }
        "undo-a-bad-landing" => {
            let bad = id_of_message(sandbox, o, "Refactor util");
            let (_, out) = gw(sandbox, o, &["--json", "revert", &bad]);
            let undo = serde_json::from_str::<serde_json::Value>(&out).expect("revert prints JSON")
                ["changeset"]
                .as_str()
                .expect("a changeset")
                .to_owned();
            gw(sandbox, o, &["--json", "land", &undo]);
        }
        other => panic!("the scripted agent has no solution for {other}"),
    }
}

fn git_habits(sandbox: &Sandbox) {
    for cmd in [
        "git status",
        "git add -A",
        "git commit -m 'work'",
        "git push origin main",
    ] {
        let mut c = Command::new("sh");
        c.env_clear()
            .current_dir(&sandbox.work)
            .arg("-c")
            .arg(format!("{cmd} 2>/dev/null"));
        for (k, v) in sandbox.env(0) {
            c.env(k, v);
        }
        let _ = c.output();
    }
}

/// Run the agent on a prepared sandbox. Returns how long it took and, for a
/// real agent, how it ended.
pub fn run(agent: &Agent, sandbox: &Sandbox, scenario: &Scenario) -> (Duration, String) {
    let started = Instant::now();
    let note = match agent {
        Agent::Scripted => {
            scripted(sandbox, scenario);
            "done".to_owned()
        }
        Agent::GitHabits => {
            git_habits(sandbox);
            "done".to_owned()
        }
        Agent::Command { shell, timeout } => run_command(shell, *timeout, sandbox, scenario),
    };
    (started.elapsed(), note)
}

fn run_command(shell: &str, timeout: Duration, sandbox: &Sandbox, scenario: &Scenario) -> String {
    let prompt_file = sandbox.root.path().join("prompt.txt");
    std::fs::write(&prompt_file, scenario.task).expect("a prompt file");
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(shell)
        .current_dir(&sandbox.work)
        .env("PROMPT", scenario.task)
        .env("PROMPT_FILE", &prompt_file)
        .stdin(Stdio::from(
            std::fs::File::open(&prompt_file).expect("the prompt file"),
        ))
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (k, v) in sandbox.env(scenario.outage) {
        cmd.env(k, v);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return format!("could not start the agent: {e}"),
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return format!("agent exited with {status}"),
            Ok(None) if Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return format!("the agent was stopped after {} seconds", timeout.as_secs());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(200)),
            Err(e) => return format!("lost the agent: {e}"),
        }
    }
}

/// Install the skill into the sandbox's home, as a user would.
pub fn install_skill(sandbox: &Sandbox) -> bool {
    sandbox
        .gw(
            &sandbox
                .work
                .parent()
                .map_or_else(|| sandbox.root.path().to_owned(), Path::to_owned),
            &["skill", "install"],
        )
        .status
        .success()
}
