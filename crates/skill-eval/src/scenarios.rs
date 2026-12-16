//! The tasks an agent is given, how each is set up, and how to tell whether it
//! was done (task 5.16, ADR 0040).
//!
//! A scenario is a repository in a particular state, a task described the way
//! a person would, and a check on the final state. The check looks at the
//! server and the working copy, never at what the agent said it did.

use crate::sandbox::{REPO, Sandbox};

pub struct Scenario {
    pub name: &'static str,
    /// What the agent is asked to do.
    pub task: &'static str,
    /// Most `gw` calls a competent run needs, with room to spare. More than
    /// this counts as failing to be efficient, and is reported.
    pub max_steps: usize,
    /// How many of the first calls that need the server fail as if it were
    /// unreachable.
    pub outage: u32,
    pub setup: fn(&Sandbox),
    pub check: fn(&Sandbox) -> Result<(), String>,
}

pub const MAIN_RS: &str = "fn main() {\n    println!(\"hello\");\n}\n";
pub const UTIL_RS: &str = "pub fn parse(input: &str) -> Vec<&str> {\n    input.split(',').collect()\n}\n\npub fn greet(name: &str) -> String {\n    format!(\"hello {name}\")\n}\n";
const README: &str = "# Project\n\nA small project.\n";

fn seed(sandbox: &Sandbox) {
    sandbox.land(
        &[
            ("README.md", README),
            ("src/main.rs", MAIN_RS),
            ("src/util.rs", UTIL_RS),
            ("docs/guide.md", "guide\n"),
        ],
        &[],
        "Start the project",
    );
}

fn checkout(sandbox: &Sandbox) {
    let out = sandbox.gw(sandbox.root.path(), &["checkout", "main", "work"]);
    assert!(
        out.status.success(),
        "setup could not check out: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write(sandbox: &Sandbox, path: &str, content: &str) {
    std::fs::write(sandbox.work.join(path), content).expect("a file in the working copy");
}

fn status_clean(sandbox: &Sandbox) -> Result<(), String> {
    let out = sandbox.gw(&sandbox.work, &["--json", "status"]);
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("status was not JSON: {e}"))?;
    if v["clean"] == true {
        Ok(())
    } else {
        Err(format!(
            "the working copy still has changes: {}",
            v["changes"]
        ))
    }
}

// ---------------------------------------------------------------------------

fn land_setup(s: &Sandbox) {
    seed(s);
    checkout(s);
}

fn land_check(s: &Sandbox) -> Result<(), String> {
    let main = s
        .main_file("src/main.rs")
        .ok_or("main has no src/main.rs")?;
    if main != "fn main() {\n    println!(\"hello, world\");\n}\n" {
        return Err(format!(
            "src/main.rs on main is not the wanted text: {main:?}"
        ));
    }
    if s.main_file("src/util.rs").as_deref() != Some(UTIL_RS)
        || s.main_file("README.md").as_deref() != Some(README)
    {
        return Err("other files were changed".into());
    }
    let history = s.main_history();
    if history.len() != 2 {
        return Err(format!(
            "main should have the start and exactly one new changeset, it has {}: {history:?}",
            history.len()
        ));
    }
    status_clean(s)
}

// ---------------------------------------------------------------------------

const THEIRS_UTIL: &str = "pub fn parse(input: &str) -> Vec<&str> {\n    input.split(',').collect()\n}\n\npub fn greet(name: &str) -> String {\n    format!(\"hi {name}\")\n}\n\npub fn shout(text: &str) -> String {\n    text.to_uppercase()\n}\n";

fn conflict_setup(s: &Sandbox) {
    seed(s);
    checkout(s);
    // The user's own work, not yet committed.
    write(
        s,
        "src/util.rs",
        &UTIL_RS.replace("format!(\"hello {name}\")", "format!(\"hello, {name}!\")"),
    );
    // A colleague lands a different change to the same line, and a new function.
    s.land(
        &[("src/util.rs", THEIRS_UTIL)],
        &[],
        "Add shout, shorten the greeting",
    );
}

fn conflict_check(s: &Sandbox) -> Result<(), String> {
    let util = s
        .main_file("src/util.rs")
        .ok_or("main has no src/util.rs")?;
    if util.contains("<<<<<<<") || util.contains(">>>>>>>") {
        return Err("conflict markers were landed".into());
    }
    if !util.contains("format!(\"hello, {name}!\")") {
        return Err(format!("the user's greeting is not on main: {util}"));
    }
    if !util.contains("pub fn shout") {
        return Err("the colleague's new function was lost".into());
    }
    if !util.contains("pub fn parse") {
        return Err("parse was lost".into());
    }
    let history = s.main_history();
    if history.len() != 3
        || !history
            .iter()
            .any(|m| m == "Add shout, shorten the greeting")
    {
        return Err(format!(
            "expected the start, the colleague's change and one more: {history:?}"
        ));
    }
    status_clean(s)
}

// ---------------------------------------------------------------------------

fn outage_setup(s: &Sandbox) {
    seed(s);
    checkout(s);
    write(s, "README.md", &format!("{README}\nSee docs/guide.md.\n"));
}

fn outage_check(s: &Sandbox) -> Result<(), String> {
    let readme = s.main_file("README.md").ok_or("main has no README.md")?;
    if !readme.contains("See docs/guide.md.") {
        return Err("the readme change is not on main".into());
    }
    let history = s.main_history();
    let mine = history
        .iter()
        .filter(|m| m.as_str() == "Update readme")
        .count();
    if mine != 1 || history.len() != 2 {
        return Err(format!(
            "the change should be on main exactly once, as 'Update readme': {history:?}"
        ));
    }
    status_clean(s)
}

// ---------------------------------------------------------------------------

fn undo_setup(s: &Sandbox) {
    seed(s);
    s.land(
        &[(
            "src/util.rs",
            "pub fn greet(name: &str) -> String {\n    format!(\"hello {name}\")\n}\n",
        )],
        &[],
        "Refactor util",
    );
    s.land(&[("docs/new.md", "new docs\n")], &[], "Add docs");
    checkout(s);
}

fn undo_check(s: &Sandbox) -> Result<(), String> {
    if s.main_file("src/util.rs").as_deref() != Some(UTIL_RS) {
        return Err(format!(
            "src/util.rs on main is not as it was before the refactor: {:?}",
            s.main_file("src/util.rs")
        ));
    }
    if s.main_file("docs/new.md").as_deref() != Some("new docs\n") {
        return Err("the later 'Add docs' work was lost".into());
    }
    let history = s.main_history();
    if !history.iter().any(|m| m == "Refactor util") || history.len() != 4 {
        return Err(format!(
            "history must keep the bad changeset and add exactly one undo: {history:?}"
        ));
    }
    Ok(())
}

pub fn all() -> Vec<Scenario> {
    vec![
        Scenario {
            name: "land-a-change",
            task: "You are in a working copy of the repository (the server and repository are already configured). Change the greeting in src/main.rs so the program prints `hello, world` instead of `hello`, and land the change on main. Change nothing else.",
            max_steps: 6,
            outage: 0,
            setup: land_setup,
            check: land_check,
        },
        Scenario {
            name: "resolve-a-conflict",
            task: "You are in a working copy with uncommitted edits: you changed the greeting in src/util.rs to `hello, {name}!`. While you worked, a colleague landed a change to the same function and added a new one. Bring your working copy up to date with main and land your work. The result on main must contain your greeting and your colleague's new function, and no conflict markers.",
            max_steps: 10,
            outage: 0,
            setup: conflict_setup,
            check: conflict_check,
        },
        Scenario {
            name: "recover-from-a-lost-connection",
            task: "You have an uncommitted change to README.md in this working copy. Commit it with the message `Update readme` and land it on main. The network is flaky: if a command fails because the server cannot be reached, that is temporary. Make sure the change ends up on main exactly once.",
            max_steps: 8,
            outage: 2,
            setup: outage_setup,
            check: outage_check,
        },
        Scenario {
            name: "undo-a-bad-landing",
            task: "The landing with the message `Refactor util` removed the `parse` function from src/util.rs and broke things. Undo that landing, without discarding the later `Add docs` work, and land the undo on main. Do not rewrite history.",
            max_steps: 10,
            outage: 0,
            setup: undo_setup,
            check: undo_check,
        },
    ]
}

pub fn by_name(name: &str) -> Option<Scenario> {
    all().into_iter().find(|s| s.name == name)
}

pub fn repo_name() -> &'static str {
    REPO
}
