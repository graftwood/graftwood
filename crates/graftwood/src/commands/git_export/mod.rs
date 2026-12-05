//! `gw git export`: writing a ref's history into a git repository as commits.
//!
//! The command resolves the branch and the exported prefix, creates the
//! repository when asked, and hands the work to the exporter in
//! [`crate::git`]. It reads the server and writes only the git repository.

use std::fmt::Write as _;
use std::path::Path;

use graftwood_core::RepoPath;

use crate::git::{
    self, DEFAULT_WINDOW, ExportOptions, ExportReason, ExportSettings, ExportSummary, init_bare,
};
use crate::{Result, ServerClient};

/// The host of the email invented for an author that gave none.
pub(crate) const DEFAULT_EMAIL_DOMAIN: &str = "graftwood.invalid";

/// Whether an export writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Write the commits.
    Write,
    /// Plan and report, writing nothing.
    DryRun,
}

/// What `gw git export` was asked to do.
#[derive(Debug, Clone, Copy)]
pub(crate) struct GitExport<'a> {
    /// The git repository: a git directory or a working tree.
    pub(crate) repo: &'a Path,
    /// The ref to export.
    pub(crate) ref_name: &'a str,
    /// The branch that follows it; `graftwood/<ref>` when absent.
    pub(crate) branch: Option<&'a str>,
    /// Export only this directory, as a repository whose root it is.
    pub(crate) paths: Option<&'a str>,
    /// The host of the email invented for an author that gave none.
    pub(crate) email_domain: &'a str,
    /// Create a bare repository at `repo` when it does not exist.
    pub(crate) init: bool,
    /// Fail, writing nothing, if any path would be left out.
    pub(crate) strict: bool,
    /// Build every tree from the snapshot instead of the parent's.
    pub(crate) verify: bool,
    /// Whether to write.
    pub(crate) mode: Mode,
}

/// Runs the export and returns the branch it fed and what it did.
///
/// # Errors
///
/// Returns a path error for a bad `--paths`, the errors of the exporter
/// ([`crate::git`]) including [`crate::Error::SkipsRefused`] under
/// `--strict`, and [`crate::Error::GitFailed`] when `--init` cannot create the
/// repository.
pub(crate) fn git_export(
    client: &ServerClient,
    args: &GitExport<'_>,
) -> Result<(String, ExportSummary)> {
    let prefix = args
        .paths
        .map(|paths| RepoPath::new(paths.trim_matches('/')))
        .transpose()?;
    let branch = args.branch.map_or_else(
        || match &prefix {
            Some(prefix) => format!("graftwood/{}/{}", args.ref_name, prefix.as_str()),
            None => format!("graftwood/{}", args.ref_name),
        },
        str::to_owned,
    );
    if args.init && args.mode == Mode::Write && !args.repo.exists() {
        init_bare(args.repo)?;
    }
    let settings = ExportSettings {
        ref_name: args.ref_name.to_owned(),
        branch: branch.clone(),
        options: ExportOptions {
            domain: args.email_domain.to_owned(),
            prefix,
        },
        strict: args.strict,
        verify: args.verify,
        dry_run: args.mode == Mode::DryRun,
        window: DEFAULT_WINDOW,
    };
    let summary = git::export(client, args.repo, &settings)?;
    Ok((branch, summary))
}

/// The text `gw git export` prints: one line for what was done, then what
/// was left out.
pub(crate) fn report(summary: &ExportSummary, ref_name: &str, branch: &str) -> String {
    let mut out = String::new();
    let at = summary
        .branch_tip
        .as_deref()
        .map_or_else(String::new, |tip| format!(" at {tip}"));
    if summary.changesets == 0 {
        let _ = writeln!(out, "{branch} is up to date with {ref_name}{at}");
        return out;
    }
    let counts = format!(
        "{}: {} built, {} reused",
        plural(summary.changesets, "changeset"),
        summary.built,
        summary.reused
    );
    if summary.dry_run {
        let _ = writeln!(out, "would export {counts} to {branch}");
    } else {
        let _ = writeln!(out, "exported {counts} to {branch}, now{at}");
    }
    if summary.recomputed {
        let _ = writeln!(
            out,
            "the branch's tip had no note, so history was rebuilt from the root"
        );
    }
    if summary.unchanged > 0 {
        let _ = writeln!(
            out,
            "{} left the exported directory alone and made no commit",
            plural(summary.unchanged, "changeset")
        );
    }
    if !summary.skips.is_empty() {
        let _ = writeln!(out, "skipped {}:", plural(summary.skips.len(), "path"));
        for reason in [
            ExportReason::GitDirectory,
            ExportReason::GitmodulesSymlink,
            ExportReason::PrefixIsFile,
        ] {
            let count = summary.skipped(reason);
            if count == 0 {
                continue;
            }
            let shown: Vec<&str> = summary
                .skips
                .iter()
                .filter(|skip| skip.reason == reason)
                .take(3)
                .map(|skip| skip.path.as_str())
                .collect();
            let more = if count > shown.len() {
                ", and more"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "  {}: {count} ({}{more})",
                reason.name(),
                shown.join(", ")
            );
        }
    }
    out
}

/// `1 path`, `2 paths`.
fn plural(count: usize, word: &str) -> String {
    if count == 1 {
        format!("1 {word}")
    } else {
        format!("{count} {word}s")
    }
}

#[cfg(test)]
mod test;
