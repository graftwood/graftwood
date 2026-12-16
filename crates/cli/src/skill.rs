//! Putting the agent skill where agents find it (task 5.17, ADR 0039).
//!
//! The skill is compiled into the binary, so the skill an agent reads always
//! matches the `gw` it is about to run. `gw skill install` copies it into a
//! skills directory (the user's, or a project's) together with a marker saying
//! which version wrote it, so a later install can tell an old copy of ours
//! from a directory it should not touch. `gw skill print` writes the whole
//! skill as one document, for agents that take instructions from a single
//! file.

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::report::{CliError, ErrorKind, Report};

type Result<T> = std::result::Result<T, CliError>;

/// Every file of the skill, by its path inside the skill directory.
pub const FILES: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("../../../skills/gw/SKILL.md")),
    (
        "references/concepts.md",
        include_str!("../../../skills/gw/references/concepts.md"),
    ),
    (
        "references/conflicts.md",
        include_str!("../../../skills/gw/references/conflicts.md"),
    ),
    (
        "references/json.md",
        include_str!("../../../skills/gw/references/json.md"),
    ),
    (
        "references/recovery.md",
        include_str!("../../../skills/gw/references/recovery.md"),
    ),
    (
        "references/sparse-and-ignore.md",
        include_str!("../../../skills/gw/references/sparse-and-ignore.md"),
    ),
    (
        "references/workflow.md",
        include_str!("../../../skills/gw/references/workflow.md"),
    ),
];

const MARKER: &str = ".gw-skill-version";

pub enum Place {
    /// `~/.claude/skills/gw`
    User,
    /// `.claude/skills/gw` in the working copy (or the current directory).
    Project,
    /// Any skills directory; the skill goes in a `gw` folder inside it.
    Dir(PathBuf),
}

fn home(env: &std::collections::HashMap<String, String>) -> Result<PathBuf> {
    env.get("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            CliError::usage("HOME is not set, so there is no user skills directory")
                .next("use --project or --dir")
        })
}

pub fn install(
    place: Place,
    project_root: &Path,
    env: &std::collections::HashMap<String, String>,
    force: bool,
) -> Result<Report> {
    let skills_dir = match place {
        Place::User => home(env)?.join(".claude").join("skills"),
        Place::Project => project_root.join(".claude").join("skills"),
        Place::Dir(d) => d,
    };
    let target = skills_dir.join("gw");
    let version = env!("CARGO_PKG_VERSION");

    let existing = target.exists();
    let marker = std::fs::read_to_string(target.join(MARKER))
        .ok()
        .map(|m| m.trim().to_owned());
    if existing {
        let identical = FILES.iter().all(|(path, content)| {
            std::fs::read_to_string(target.join(path)).is_ok_and(|c| c == *content)
        });
        if identical && marker.as_deref() == Some(version) {
            return Ok(Report::new(
                "skill",
                format!("the skill in {} is already up to date\n", target.display()),
                json!({"action": "install", "path": target, "result": "up_to_date", "version": version}),
            ));
        }
        // Ours from another version is replaced. Anything else is left alone
        // unless asked, since it may be someone's own work.
        let ours_from_elsewhere = marker.as_deref().is_some_and(|m| m != version);
        if !(ours_from_elsewhere || force) {
            let why = if marker.is_none() {
                "it was not written by gw"
            } else {
                "it has been edited"
            };
            return Err(CliError::new(
                ErrorKind::Failed,
                format!(
                    "{} already exists and {why}, so it was not overwritten",
                    target.display()
                ),
            )
            .next("run again with --force to replace it"));
        }
    }

    for (path, content) in FILES {
        let file = target.join(path);
        std::fs::create_dir_all(file.parent().expect("a file has a parent"))?;
        std::fs::write(&file, content)?;
    }
    std::fs::write(target.join(MARKER), format!("{version}\n"))?;
    Ok(Report::new(
        "skill",
        format!(
            "installed the gw skill {version} into {}\n",
            target.display()
        ),
        json!({
            "action": "install",
            "path": target,
            "result": if existing { "replaced" } else { "installed" },
            "version": version,
            "files": FILES.iter().map(|(p, _)| p).collect::<Vec<_>>(),
        }),
    ))
}

/// The skill as one document: the front, then each reference under its path.
pub fn print() -> Report {
    let version = env!("CARGO_PKG_VERSION");
    let mut text = String::new();
    for (i, (path, content)) in FILES.iter().enumerate() {
        if i == 0 {
            // The frontmatter is for skill loaders, not for a single document.
            let body = content.split_once("\n---\n").map_or(*content, |(_, b)| b);
            text.push_str(body.trim_start());
        } else {
            text.push_str(&format!("\n\n---\n\n<!-- {path} -->\n\n{content}"));
        }
    }
    Report::new(
        "skill",
        text,
        json!({
            "action": "print",
            "version": version,
            "files": FILES.iter().map(|(p, c)| json!({"path": p, "content": c})).collect::<Vec<_>>(),
        }),
    )
}
