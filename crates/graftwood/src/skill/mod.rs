//! The agent skill: the files under `skills/graftwood/`, embedded in the binary.
//!
//! The directory is the one source. `crates/graftwood/skills` is a symlink to
//! the repository's `skills/`, so the files are in the published crate as well as
//! in the workspace, and [`FILES`] reads them at build time. A test keeps the
//! table equal to the directory.

use std::path::{Path, PathBuf};

use crate::{Error, Result, workcopy};

/// The skill's name, and the directory it installs into.
pub(crate) const NAME: &str = "graftwood";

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

/// The text of one file of the skill.
///
/// # Errors
///
/// Returns [`Error::SkillFileNotFound`] naming the files there are.
pub(crate) fn file(name: &str) -> Result<&'static str> {
    FILES
        .iter()
        .find(|(path, _)| *path == name)
        .map(|(_, text)| *text)
        .ok_or_else(|| Error::SkillFileNotFound {
            name: name.to_owned(),
            available: FILES
                .iter()
                .map(|(path, _)| *path)
                .collect::<Vec<_>>()
                .join(", "),
        })
}

/// What an install did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Installed {
    /// The directory the skill is in: `DIR/graftwood`.
    pub(crate) dir: PathBuf,
    /// Files written.
    pub(crate) written: usize,
    /// Files that were already as they should be.
    pub(crate) unchanged: usize,
}

/// Writes the skill into `dir/graftwood`, creating what is missing.
///
/// It never deletes: a file there that is not the skill's is left alone. A file
/// of the skill that differs from the embedded one is an error unless `force`
/// is set, and then nothing at all is written, so an install is all or
/// nothing in what it refuses. Each file is written beside its destination and
/// renamed into place, so a killed install leaves every file whole.
///
/// # Errors
///
/// Returns [`Error::SkillExists`] for a differing file without `force`, and
/// [`Error::Io`] when a file cannot be read or written.
pub(crate) fn install(dir: &Path, force: bool) -> Result<Installed> {
    let target = dir.join(NAME);
    let mut changed = Vec::new();
    for (path, text) in FILES {
        let destination = target.join(path);
        match std::fs::read(&destination) {
            Ok(existing) if existing == text.as_bytes() => {}
            Ok(_) if !force => return Err(Error::SkillExists { path: destination }),
            Ok(_) => changed.push((destination, *text)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                changed.push((destination, *text));
            }
            Err(error) => return Err(workcopy::io_error(&destination)(error)),
        }
    }
    let unchanged = FILES.len() - changed.len();
    let written = changed.len();
    for (destination, text) in changed {
        write_whole(&destination, text)?;
    }
    Ok(Installed {
        dir: target,
        written,
        unchanged,
    })
}

/// Writes `text` to `destination` by creating a sibling and renaming it.
fn write_whole(destination: &Path, text: &str) -> Result<()> {
    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(workcopy::io_error(parent))?;
    let name = destination
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let staging = parent.join(format!(".{name}.gw-skill-{}", std::process::id()));
    std::fs::write(&staging, text).map_err(workcopy::io_error(&staging))?;
    std::fs::rename(&staging, destination).map_err(workcopy::io_error(destination))
}

#[cfg(test)]
mod scenarios;
#[cfg(test)]
mod test;
