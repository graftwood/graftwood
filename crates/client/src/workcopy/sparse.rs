//! Sparse checkouts (task 5.5, ADR 0034).
//!
//! A sparse working copy holds only some directories of the repository. The
//! client never asks for the trees or blobs of the rest, so it costs nothing
//! to have a huge repository with a small checkout. The rule is the one git
//! calls cone mode: everything under a chosen directory, plus the files that
//! sit directly in each directory above a chosen one, so the top of the tree
//! (a README, a build file) is always there.

use graftwood_core::RepoPath;

use super::checkout::{remove_file, write_files};
use super::scan::WorkChange;
use super::state::WorkingCopy;
use super::{Result, WorkError};
use crate::fetch::{ObjectSource, Remote, Selector};

/// Directories as written by a user, checked and put in one canonical form:
/// no leading or trailing slash, no duplicates, none inside another, sorted.
pub fn normalize_sparse(dirs: &[String]) -> Result<Vec<String>> {
    let mut clean: Vec<String> = Vec::new();
    for dir in dirs {
        let trimmed = dir.trim().trim_matches('/');
        RepoPath::new(trimmed)
            .map_err(|e| WorkError::Refused(format!("{dir:?} is not a directory path: {e}")))?;
        clean.push(trimmed.to_owned());
    }
    clean.sort();
    clean.dedup();
    let keep: Vec<String> = clean
        .iter()
        .filter(|d| {
            !clean
                .iter()
                .any(|other| other != *d && d.starts_with(&format!("{other}/")))
        })
        .cloned()
        .collect();
    Ok(keep)
}

/// Which parts of a tree a sparse set wants. An empty set wants everything.
#[derive(Clone, Debug, Default)]
pub struct SparseSelector {
    dirs: Vec<String>,
}

impl SparseSelector {
    pub fn new(dirs: Vec<String>) -> Self {
        Self { dirs }
    }

    fn inside_a_chosen_dir(&self, path: &str) -> bool {
        self.dirs
            .iter()
            .any(|d| path == d || path.starts_with(&format!("{d}/")))
    }

    /// Whether `dir` is above a chosen directory.
    fn above_a_chosen_dir(&self, dir: &str) -> bool {
        dir.is_empty() || self.dirs.iter().any(|d| d.starts_with(&format!("{dir}/")))
    }
}

impl Selector for SparseSelector {
    fn wants_dir(&self, path: &str) -> bool {
        self.dirs.is_empty() || self.inside_a_chosen_dir(path) || self.above_a_chosen_dir(path)
    }

    fn wants_file(&self, path: &str) -> bool {
        if self.dirs.is_empty() || self.inside_a_chosen_dir(path) {
            return true;
        }
        let parent = path.rsplit_once('/').map_or("", |(p, _)| p);
        self.above_a_chosen_dir(parent)
    }
}

impl WorkingCopy {
    /// The selector for this working copy's sparse set.
    pub fn selector(&self) -> Result<SparseSelector> {
        Ok(SparseSelector::new(self.sparse()?))
    }

    /// Change which directories the working copy holds. New ones are fetched
    /// and written. Ones no longer wanted are removed, which is refused if
    /// they hold changes that would be lost, unless `force` says to discard
    /// them.
    pub fn set_sparse_dirs<S: ObjectSource>(
        &mut self,
        remote: &mut Remote<'_, S>,
        dirs: &[String],
        force: bool,
    ) -> Result<SparseChange> {
        let new_dirs = normalize_sparse(dirs)?;
        let selector = SparseSelector::new(new_dirs.clone());
        let tree = self
            .base_tree()?
            .ok_or_else(|| WorkError::Refused("this working copy has no base yet".into()))?;
        let wanted = remote.list_files(&tree, &selector)?;
        let wanted_paths: std::collections::HashSet<&str> =
            wanted.iter().map(|(p, _)| p.as_str()).collect();

        let tracked = self.tracked()?;
        let leaving: Vec<&str> = tracked
            .iter()
            .map(|t| t.path.as_str())
            .filter(|p| !wanted_paths.contains(p))
            .collect();
        if !force && !leaving.is_empty() {
            let status = self.status()?;
            let lost: Vec<String> = status
                .changes
                .iter()
                .filter(|c| matches!(c, WorkChange::Modified { .. }) && leaving.contains(&c.path()))
                .map(|c| c.path().to_owned())
                .collect();
            if !lost.is_empty() {
                return Err(WorkError::Refused(format!(
                    "narrowing the checkout would discard changes to {}; commit or discard them first, or use force",
                    lost.join(", ")
                )));
            }
        }

        let have: std::collections::HashSet<&str> =
            tracked.iter().map(|t| t.path.as_str()).collect();
        let to_add: Vec<_> = wanted
            .iter()
            .filter(|(p, _)| !have.contains(p.as_str()))
            .cloned()
            .collect();
        write_files(self, remote, &to_add)?;
        for path in &leaving {
            remove_file(&self.root, path)?;
            self.remove(path)?;
        }
        self.set_sparse(&new_dirs)?;
        Ok(SparseChange {
            added: to_add.len(),
            removed: leaving.len(),
        })
    }
}

/// What changing the sparse set did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SparseChange {
    pub added: usize,
    pub removed: usize,
}
