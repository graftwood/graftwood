//! The agent skill: the files under `skills/graftwood/`, embedded in the binary.
//!
//! The directory is the one source. `crates/graftwood/skills` is a symlink to
//! the repository's `skills/`, so the files are in the published crate as well as
//! in the workspace, and [`FILES`] reads them at build time. A test keeps the
//! table equal to the directory.

/// Every file of the skill, as `(path inside the skill, contents)`.
pub(crate) const FILES: &[(&str, &str)] = &[
    ("SKILL.md", include_str!("../../skills/graftwood/SKILL.md")),
    (
        "references/commands.md",
        include_str!("../../skills/graftwood/references/commands.md"),
    ),
    (
        "references/git.md",
        include_str!("../../skills/graftwood/references/git.md"),
    ),
    (
        "references/recovery.md",
        include_str!("../../skills/graftwood/references/recovery.md"),
    ),
];

#[cfg(test)]
mod test;
