//! The agent skill must stay true (task 5.15, ADR 0039).
//!
//! Every `gw` command and flag the skill mentions must exist, its examples
//! must run against a real server, and its structure must hold together.

mod common;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use common::*;
use graftwood_server::net::AllowAll;

fn skill_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/gw")
}

fn markdown_files() -> Vec<PathBuf> {
    let mut files = vec![skill_dir().join("SKILL.md")];
    let mut refs: Vec<PathBuf> = std::fs::read_dir(skill_dir().join("references"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "md"))
        .collect();
    refs.sort();
    files.extend(refs);
    files
}

fn help(args: &[&str]) -> String {
    let out = Command::new(GW).args(args).arg("--help").output().unwrap();
    assert!(out.status.success(), "gw {args:?} --help");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn subcommands() -> BTreeSet<String> {
    let text = help(&[]);
    let mut in_commands = false;
    let mut names = BTreeSet::new();
    for line in text.lines() {
        if line.starts_with("Commands:") {
            in_commands = true;
        } else if in_commands {
            if !line.starts_with("  ") {
                break;
            }
            if let Some(name) = line.split_whitespace().next()
                && name != "help"
            {
                names.insert(name.to_owned());
            }
        }
    }
    names
}

/// Every piece of text in the skill that is a `gw` command line: inline code
/// that starts with `gw `, and lines in code blocks that start with `gw ` or
/// `$ gw `.
fn gw_command_lines(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut in_block = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_block = !in_block;
            continue;
        }
        if in_block {
            let l = line.trim();
            let l = l.strip_prefix("$ ").unwrap_or(l);
            if l.starts_with("gw ") {
                found.push(l.to_owned());
            }
        } else {
            for (i, span) in line.split('`').enumerate() {
                if i % 2 == 1 && span.starts_with("gw ") {
                    found.push(span.to_owned());
                }
            }
        }
    }
    found
}

/// Split a command line into words, dropping a trailing `# comment` and
/// treating quoted text as one word.
fn words(line: &str) -> Vec<String> {
    let line = line.split(" # ").next().unwrap_or(line);
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in line.chars() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '"' | '\'') => quote = Some(ch),
            (None, c) if c.is_whitespace() => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            (None, c) => current.push(c),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

#[test]
fn every_command_and_flag_the_skill_mentions_exists() {
    let commands = subcommands();
    assert!(
        commands.contains("status") && commands.contains("commit"),
        "{commands:?}"
    );
    let global = help(&[]);
    let mut helps: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut checked = 0;

    for file in markdown_files() {
        let text = std::fs::read_to_string(&file).unwrap();
        for line in gw_command_lines(&text) {
            let words = words(&line);
            let mut i = 1; // after "gw"
            let mut sub: Option<String> = None;
            let mut flags: Vec<String> = Vec::new();
            while i < words.len() {
                let w = &words[i];
                if matches!(w.as_str(), "--server" | "--repo" | "-C") {
                    flags.push(w.clone());
                    i += 2;
                    continue;
                }
                if w.starts_with('-') {
                    flags.extend(
                        w.split('|')
                            .map(|f| f.split('=').next().unwrap().to_owned()),
                    );
                } else if sub.is_none() && !w.starts_with('<') {
                    sub = Some(w.clone());
                }
                i += 1;
            }
            let at = format!(
                "{} in `{line}`",
                file.file_name().unwrap().to_string_lossy()
            );
            let Some(sub) = sub else {
                // Only global flags, as in `gw --help`.
                for flag in flags.iter().filter(|f| f.starts_with('-') && f.len() > 1) {
                    assert!(
                        global
                            .split(|c: char| !(c.is_alphanumeric() || c == '-'))
                            .any(|t| t == flag),
                        "gw has no flag {flag}: {at}"
                    );
                }
                checked += 1;
                continue;
            };
            assert!(commands.contains(&sub), "gw has no command {sub:?}: {at}");
            let sub_help = helps.entry(sub.clone()).or_insert_with(|| help(&[&sub]));
            for flag in flags.iter().filter(|f| f.starts_with('-') && f.len() > 1) {
                let whole_flag = |text: &str| {
                    text.split(|c: char| !(c.is_alphanumeric() || c == '-'))
                        .any(|t| t == flag)
                };
                let known = whole_flag(sub_help) || whole_flag(&global);
                assert!(known, "gw {sub} has no flag {flag}: {at}");
            }
            checked += 1;
        }
    }
    assert!(
        checked > 40,
        "only {checked} command lines were checked, did the skill lose its examples?"
    );
}

/// The example sessions: fenced blocks marked `gw-session`, each line `$ cmd`,
/// optionally ending `# exit N` for the expected exit code (0 if absent).
fn sessions() -> Vec<(String, Vec<(String, i32)>)> {
    let mut out = Vec::new();
    for file in markdown_files() {
        let text = std::fs::read_to_string(&file).unwrap();
        let mut block: Option<Vec<(String, i32)>> = None;
        for line in text.lines() {
            let t = line.trim_start();
            if t.starts_with("```gw-session") {
                block = Some(Vec::new());
            } else if t.starts_with("```") {
                if let Some(b) = block.take() {
                    out.push((file.file_name().unwrap().to_string_lossy().into_owned(), b));
                }
            } else if let Some(b) = block.as_mut() {
                let cmd = line
                    .trim()
                    .strip_prefix("$ ")
                    .unwrap_or_else(|| panic!("a session line must start with `$ `: {line:?}"));
                let (cmd, expect) = match cmd.rsplit_once("# exit ") {
                    Some((c, n)) => (c.trim(), n.trim().parse().unwrap()),
                    None => (cmd, 0),
                };
                b.push((cmd.to_owned(), expect));
            }
        }
    }
    out
}

#[test]
fn the_example_sessions_run_and_behave_as_written() {
    let all = sessions();
    assert!(all.len() >= 2, "the skill should have runnable examples");
    for (file, lines) in all {
        let env = Env::new();
        let mut c = env.client();
        publish(
            &mut c,
            None,
            &[
                ("README.md", "# Project\n\nThe readme.\n"),
                ("src/main.rs", "fn main() {}\n"),
                ("src/util.rs", "pub fn util() {}\n"),
                ("docs/guide.md", "guide\n"),
            ],
            &[],
        );
        let bin = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(GW, bin.path().join("gw")).unwrap();

        let mut script = String::new();
        for (n, (cmd, expect)) in lines.iter().enumerate() {
            script.push_str(&format!(
                "{cmd}\nrc=$?\nif [ \"$rc\" -ne {expect} ]; then echo \"line {}: `{}` exited $rc, expected {expect}\" >&2; exit 99; fi\n",
                n + 1,
                cmd.replace(['"', '`'], "'")
            ));
        }
        let out = Command::new("sh")
            .arg("-c")
            .arg(&script)
            .current_dir(env.work.path())
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", bin.path().display()))
            .env("HOME", env.home.path())
            .env("GW_SERVER", env.server.addr.to_string())
            .env("GW_REPO", "project")
            .env("GW_AUTHOR", "Agent <agent@example.com>")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "a session in {file} failed:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn the_skill_is_well_formed() {
    let skill = std::fs::read_to_string(skill_dir().join("SKILL.md")).unwrap();
    let rest = skill
        .strip_prefix("---\n")
        .expect("SKILL.md starts with frontmatter");
    let (front, body) = rest.split_once("\n---\n").expect("frontmatter ends");
    let field = |name: &str| {
        front
            .lines()
            .find_map(|l| l.strip_prefix(&format!("{name}: ")))
            .unwrap_or_else(|| panic!("frontmatter has no {name}"))
            .to_owned()
    };
    assert_eq!(field("name"), "gw");
    let description = field("description");
    assert!(
        description.len() > 80 && description.len() <= 1024,
        "{} chars",
        description.len()
    );
    assert!(description.contains("graftwood") && description.contains("gw"));

    // Every reference is linked from the front, and every link exists.
    let on_disk: BTreeSet<String> = markdown_files()
        .iter()
        .skip(1)
        .map(|p| format!("references/{}", p.file_name().unwrap().to_string_lossy()))
        .collect();
    let linked: BTreeSet<String> = body
        .split('`')
        .enumerate()
        .filter(|(i, s)| i % 2 == 1 && s.starts_with("references/") && s.ends_with(".md"))
        .map(|(_, s)| s.to_owned())
        .collect();
    assert_eq!(
        linked, on_disk,
        "SKILL.md must say when to read each reference, and name only real ones"
    );

    // The front must stay short: that is what is loaded on every use.
    assert!(
        skill.lines().count() < 80,
        "SKILL.md has {} lines",
        skill.lines().count()
    );

    // It must warn off git habits, and name the exit codes.
    assert!(body.contains("no `push`"), "it must say there is no push");
    for code in [
        "0 ok",
        "3 worked",
        "4 server",
        "5 bad",
        "6 a name",
        "7 the working",
        "2 you",
        "8 server",
        "1 anything",
    ] {
        assert!(body.contains(code), "the exit-code summary lacks {code:?}");
    }
}

#[test]
fn what_the_skill_says_about_exit_codes_matches_the_tool() {
    let env = Env::new();
    let schema = env.gw(&["schema"]).json();
    let codes = schema["exit_codes"].as_object().unwrap();
    let recovery = std::fs::read_to_string(skill_dir().join("references/recovery.md")).unwrap();
    for (code, meaning) in codes {
        if code == "0" || code == "3" || code == "1" {
            continue;
        }
        assert!(
            recovery
                .lines()
                .any(|l| l.starts_with(&format!("| {code} |"))),
            "recovery.md has no row for exit code {code} ({meaning})"
        );
    }
    let conflicts = std::fs::read_to_string(skill_dir().join("references/conflicts.md")).unwrap();
    assert!(conflicts.contains("Exit code 3"));
    // And what it says about the schema field names is real.
    let json_doc = std::fs::read_to_string(skill_dir().join("references/json.md")).unwrap();
    for kind in [
        "failed",
        "usage",
        "unavailable",
        "unauthorized",
        "not_found",
        "working_copy",
        "unsupported",
    ] {
        assert!(
            json_doc.contains(kind),
            "json.md does not list the error kind {kind}"
        );
    }
    let _ = Arc::new(AllowAll);
}

// ---- distribution (task 5.17) ----

fn skill_files_on_disk() -> BTreeSet<String> {
    markdown_files()
        .iter()
        .map(|p| {
            p.strip_prefix(skill_dir())
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn read_all(dir: &Path) -> std::collections::BTreeMap<String, String> {
    fn walk(base: &Path, dir: &Path, out: &mut std::collections::BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                walk(base, &e.path(), out);
            } else {
                out.insert(
                    e.path()
                        .strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    std::fs::read_to_string(e.path()).unwrap(),
                );
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

#[test]
fn the_skill_in_the_binary_is_the_skill_in_the_repository() {
    let env = Env::new();
    let printed = env.gw(&["--json", "skill", "print"]).json();
    let embedded: std::collections::BTreeMap<String, String> = printed["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap().to_owned(),
                f["content"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        embedded.keys().cloned().collect::<BTreeSet<_>>(),
        skill_files_on_disk(),
        "the binary embeds every file, and only those"
    );
    for (path, content) in &embedded {
        assert_eq!(
            &std::fs::read_to_string(skill_dir().join(path)).unwrap(),
            content,
            "{path}"
        );
    }
}

#[test]
fn print_gives_one_document_without_frontmatter() {
    let env = Env::new();
    let out = env.gw(&["skill", "print"]);
    assert_eq!(out.code, 0);
    assert!(
        !out.out.starts_with("---"),
        "frontmatter is for skill loaders"
    );
    assert!(out.out.starts_with("# Working with graftwood using `gw`"));
    for reference in [
        "concepts",
        "conflicts",
        "json",
        "recovery",
        "sparse-and-ignore",
        "workflow",
    ] {
        assert!(
            out.out
                .contains(&format!("<!-- references/{reference}.md -->")),
            "{reference}"
        );
    }
}

#[test]
fn install_puts_the_skill_where_asked_and_is_safe_to_repeat() {
    let env = Env::new();
    // The user's skills directory.
    let user = env.gw(&["--json", "skill", "install"]);
    assert_eq!(user.code, 0, "{}{}", user.out, user.err);
    let target = env.home.path().join(".claude/skills/gw");
    assert_eq!(user.json()["path"], target.to_str().unwrap());
    assert_eq!(user.json()["result"], "installed");
    let installed = read_all(&target);
    assert!(installed.contains_key("SKILL.md") && installed.contains_key("references/recovery.md"));
    assert_eq!(
        installed[".gw-skill-version"].trim(),
        env!("CARGO_PKG_VERSION")
    );

    // Again: nothing to do.
    assert_eq!(
        env.gw(&["--json", "skill", "install"]).json()["result"],
        "up_to_date"
    );

    // A project, and an arbitrary skills directory.
    let project = env.dir("proj");
    std::fs::create_dir_all(&project).unwrap();
    assert_eq!(
        env.gw_in(&project, &["skill", "install", "--project"], &[])
            .code,
        0
    );
    assert!(project.join(".claude/skills/gw/SKILL.md").exists());
    let elsewhere = env.dir("elsewhere");
    let dir = elsewhere.to_str().unwrap();
    assert_eq!(env.gw(&["skill", "install", "--to", dir]).code, 0);
    assert!(elsewhere.join("gw/references/json.md").exists());
}

#[test]
fn install_replaces_its_own_old_copies_but_not_other_peoples_work() {
    let env = Env::new();
    let target = env.home.path().join(".claude/skills/gw");
    env.gw(&["skill", "install"]);

    // An edited copy of this version is not clobbered.
    std::fs::write(target.join("SKILL.md"), "my own version\n").unwrap();
    let refused = env.gw(&["--json", "skill", "install"]);
    assert_eq!(refused.code, 1);
    assert!(
        refused.json()["error"]["next"]
            .as_str()
            .unwrap()
            .contains("--force")
    );
    assert_eq!(
        std::fs::read_to_string(target.join("SKILL.md")).unwrap(),
        "my own version\n"
    );
    assert_eq!(env.gw(&["skill", "install", "--force"]).code, 0);
    assert!(
        std::fs::read_to_string(target.join("SKILL.md"))
            .unwrap()
            .starts_with("---\nname: gw")
    );

    // A copy written by another version of gw is upgraded without asking.
    std::fs::write(target.join(".gw-skill-version"), "0.0.1\n").unwrap();
    std::fs::write(target.join("SKILL.md"), "an old skill\n").unwrap();
    let upgraded = env.gw(&["--json", "skill", "install"]);
    assert_eq!(
        (
            upgraded.code,
            upgraded.json()["result"].as_str().map(str::to_owned)
        ),
        (0, Some("replaced".to_owned()))
    );
    assert!(
        std::fs::read_to_string(target.join("SKILL.md"))
            .unwrap()
            .starts_with("---\nname: gw")
    );

    // A directory that is not ours at all is left alone.
    let foreign = env.dir("foreign");
    std::fs::create_dir_all(foreign.join("gw")).unwrap();
    std::fs::write(foreign.join("gw/notes.txt"), "someone else's\n").unwrap();
    let out = env.gw(&["skill", "install", "--to", foreign.to_str().unwrap()]);
    assert_eq!(out.code, 1);
    assert!(out.err.contains("not written by gw"), "{}", out.err);
    assert!(foreign.join("gw/notes.txt").exists());
}
