//! Turning one changeset into the commit that represents it.
//!
//! Everything here is a pure function of the changeset and a few facts about
//! the repository the caller looks up, so it is tested without one. A changeset
//! either maps to a commit the repository already holds ([`Planned::Reuse`]),
//! to the steps that build a new one ([`Planned::Build`]), or, under
//! `--paths`, to nothing at all ([`Planned::Nothing`]).

use std::collections::BTreeMap;

use graftwood_core::{Change, Changeset, EntryKind, ObjectId, RepoPath};

use crate::git::ident::{self, Idents};

/// How many skipped paths `export.skipped` lists before saying how many more.
const LISTED: usize = 5;

/// What the caller asked for.
#[derive(Debug, Clone)]
pub(crate) struct Options {
    /// The host of the email invented for an author that gave none.
    pub(crate) domain: String,
    /// Export only this directory, as a repository whose root it is.
    pub(crate) prefix: Option<RepoPath>,
}

/// What the repository is known to hold, as far as one changeset needs.
pub(crate) struct Known<'a> {
    /// Whether the repository holds the commit with this hex id.
    pub(crate) held: &'a dyn Fn(&str) -> bool,
    /// Whether a commit the repository holds can follow the previous exported
    /// commit as it is: its first parent is that commit, or it has none and
    /// this is the root.
    pub(crate) fits: &'a dyn Fn(&str) -> bool,
    /// The commit each of the changeset's second and later parents was
    /// exported as, or `None` for one that was not.
    pub(crate) extra_parents: &'a [Option<String>],
}

/// One change to a commit's tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    /// Start from an empty tree.
    DeleteAll,
    /// Remove a path.
    Delete(String),
    /// Set a path to a Graftwood blob.
    Set {
        /// Git's octal mode.
        mode: &'static str,
        /// The blob's id on the server.
        blob: ObjectId,
        /// The path from the root of the exported tree.
        path: String,
    },
}

/// Why a path is not exported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reason {
    /// A path with a `.git` component, in any letter case.
    GitDirectory,
    /// A symlink named `.gitmodules`, which git refuses to check out.
    GitmodulesSymlink,
    /// A file at the exported prefix itself, which cannot be a root.
    PrefixIsFile,
}

impl Reason {
    /// The words the summary and the commit's note use.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::GitDirectory => "path with a .git component",
            Self::GitmodulesSymlink => ".gitmodules symlink",
            Self::PrefixIsFile => "file at the exported prefix",
        }
    }
}

/// A path that was left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Skip {
    /// The path as the changeset names it.
    pub(crate) path: String,
    /// Why it was left out.
    pub(crate) reason: Reason,
}

/// A commit to build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Build {
    /// The author and committer lines.
    pub(crate) idents: Idents,
    /// The `encoding` header, when the changeset was imported with one.
    pub(crate) encoding: Option<String>,
    /// The message, exactly as the changeset has it.
    pub(crate) message: String,
    /// The changes to the first parent's tree, deletes first.
    pub(crate) steps: Vec<Step>,
    /// The second and later parents, as commit ids.
    pub(crate) merged: Vec<String>,
    /// What this export adds to the commit's note: `export.skipped`,
    /// `export.dropped-parents`, and `export.reuse-refused`, only when there is
    /// something to say.
    pub(crate) extra: BTreeMap<String, String>,
    /// The paths left out.
    pub(crate) skips: Vec<Skip>,
}

/// What a changeset becomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Planned {
    /// The repository already holds the commit the changeset was imported
    /// from, and the changeset has not changed it.
    Reuse(String),
    /// A new commit.
    Build(Box<Build>),
    /// Nothing: under `--paths`, the changeset leaves the prefix alone.
    Nothing,
}

/// Plans the commit for `changeset`.
pub(crate) fn plan(changeset: &Changeset, options: &Options, known: &Known<'_>) -> Planned {
    let meta = &changeset.metadata;
    let mut refused = false;
    if options.prefix.is_none()
        && !meta.contains_key("rebased-from")
        && let Some(commit) = meta.get("git.commit")
        && (known.held)(commit)
    {
        if (known.fits)(commit) {
            return Planned::Reuse(commit.clone());
        }
        refused = true;
    }
    let (steps, skips) = steps(&changeset.changes, options);
    if options.prefix.is_some() && steps.is_empty() && skips.is_empty() {
        return Planned::Nothing;
    }
    let mut extra = BTreeMap::new();
    if !skips.is_empty() {
        extra.insert("export.skipped".to_owned(), describe(&skips));
    }
    if refused {
        extra.insert(
            "export.reuse-refused".to_owned(),
            "its first parent is not the previous exported commit".to_owned(),
        );
    }
    let merged = merged_parents(changeset, known, &mut extra);
    Planned::Build(Box::new(Build {
        idents: ident::for_changeset(changeset, &options.domain),
        encoding: meta.get("git.encoding").cloned(),
        message: changeset.message.clone(),
        steps,
        merged,
        extra,
        skips,
    }))
}

/// The steps that rebuild a whole snapshot from nothing, for `--verify`:
/// everything the exporter would have put in the tree.
pub(crate) fn snapshot_steps(
    files: &[(RepoPath, EntryKind, ObjectId)],
    options: &Options,
) -> (Vec<Step>, Vec<Skip>) {
    let mut steps = vec![Step::DeleteAll];
    let mut skips = Vec::new();
    for (path, kind, blob) in files {
        set(path, *kind, *blob, options, &mut steps, &mut skips);
    }
    (steps, skips)
}

/// The second and later parents of the commit, and a note of any dropped.
fn merged_parents(
    changeset: &Changeset,
    known: &Known<'_>,
    extra: &mut BTreeMap<String, String>,
) -> Vec<String> {
    if changeset.parents.len() > 1 {
        let merged: Vec<String> = known.extra_parents.iter().flatten().cloned().collect();
        let dropped = changeset.parents.len() - 1 - merged.len();
        if dropped > 0 {
            extra.insert("export.dropped-parents".to_owned(), dropped.to_string());
        }
        return merged;
    }
    // A commit imported with several parents keeps the extra ones only as
    // metadata; they come back only when the repository has every one.
    let listed: Vec<&str> = changeset
        .metadata
        .get("git.merged-parents")
        .map(|list| list.split(',').filter(|id| !id.is_empty()).collect())
        .unwrap_or_default();
    if !listed.is_empty() && listed.iter().all(|id| (known.held)(id)) {
        listed.into_iter().map(str::to_owned).collect()
    } else {
        Vec::new()
    }
}

/// The tree steps for a changeset's changes, deletes first, and the paths
/// left out.
fn steps(changes: &[Change], options: &Options) -> (Vec<Step>, Vec<Skip>) {
    let mut deletes = Vec::new();
    let mut sets = Vec::new();
    let mut skips = Vec::new();
    for change in changes {
        match change {
            Change::Delete { path } => delete(path, options, &mut deletes),
            Change::Upsert { path, kind, blob } => {
                set(path, *kind, *blob, options, &mut sets, &mut skips);
            }
        }
    }
    deletes.extend(sets);
    (deletes, skips)
}

fn delete(path: &RepoPath, options: &Options, steps: &mut Vec<Step>) {
    if is_git_directory(path) {
        return;
    }
    match relative(path, options) {
        Relative::Inside(rest) => steps.push(Step::Delete(rest)),
        Relative::Prefix => steps.push(Step::DeleteAll),
        Relative::Outside => {}
    }
}

fn set(
    path: &RepoPath,
    kind: EntryKind,
    blob: ObjectId,
    options: &Options,
    steps: &mut Vec<Step>,
    skips: &mut Vec<Skip>,
) {
    let Some(mode) = mode(kind) else { return };
    let reason = if is_git_directory(path) {
        Some(Reason::GitDirectory)
    } else if kind == EntryKind::Symlink && is_gitmodules(path) {
        Some(Reason::GitmodulesSymlink)
    } else {
        None
    };
    let relative = relative(path, options);
    if matches!(relative, Relative::Outside) {
        return;
    }
    if let Some(reason) = reason {
        skips.push(Skip {
            path: path.as_str().to_owned(),
            reason,
        });
        return;
    }
    match relative {
        Relative::Inside(rest) => steps.push(Step::Set {
            mode,
            blob,
            path: rest,
        }),
        Relative::Prefix => {
            steps.push(Step::DeleteAll);
            skips.push(Skip {
                path: path.as_str().to_owned(),
                reason: Reason::PrefixIsFile,
            });
        }
        Relative::Outside => {}
    }
}

/// Where a path is relative to the exported prefix.
enum Relative {
    /// Under the prefix (or there is none), at this path from its root.
    Inside(String),
    /// Exactly the prefix.
    Prefix,
    /// Somewhere else.
    Outside,
}

fn relative(path: &RepoPath, options: &Options) -> Relative {
    let Some(prefix) = &options.prefix else {
        return Relative::Inside(path.as_str().to_owned());
    };
    if path.as_str() == prefix.as_str() {
        return Relative::Prefix;
    }
    path.as_str()
        .strip_prefix(prefix.as_str())
        .and_then(|rest| rest.strip_prefix('/'))
        .map_or(Relative::Outside, |rest| Relative::Inside(rest.to_owned()))
}

fn mode(kind: EntryKind) -> Option<&'static str> {
    match kind {
        EntryKind::File => Some("100644"),
        EntryKind::Executable => Some("100755"),
        EntryKind::Symlink => Some("120000"),
        EntryKind::Tree => None,
    }
}

/// A path git would take for its own directory.
fn is_git_directory(path: &RepoPath) -> bool {
    path.components()
        .any(|part| part.eq_ignore_ascii_case(".git"))
}

fn is_gitmodules(path: &RepoPath) -> bool {
    path.components()
        .last()
        .is_some_and(|name| name.eq_ignore_ascii_case(".gitmodules"))
}

/// `3 skipped: path with a .git component a; ...`, listing the first few.
fn describe(skips: &[Skip]) -> String {
    let listed: Vec<String> = skips
        .iter()
        .take(LISTED)
        .map(|skip| format!("{}: {}", skip.reason.name(), skip.path))
        .collect();
    let more = if skips.len() > LISTED {
        format!("; and {} more", skips.len() - LISTED)
    } else {
        String::new()
    };
    format!("{} skipped: {}{more}", skips.len(), listed.join("; "))
}

#[cfg(test)]
mod test;
