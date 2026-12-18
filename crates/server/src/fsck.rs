//! The integrity checker, an fsck for a repository (task 8.5, ADR 0056).
//!
//! Every object is named by its hash, so a damaged one is detectable, and
//! every reference between objects can be followed. The checker verifies, for
//! one repository:
//!
//! - every changeset in the log decodes and hashes to its ID, its parents are
//!   in the log, and its stored parents and generation number agree with it;
//! - every ref, and every value a ref has ever had, names a changeset that
//!   exists;
//! - every changeset's root tree can be built, every tree reachable from them
//!   exists and hashes to its ID, and every blob they name exists (and, if
//!   asked, hashes to its ID);
//! - with `recompute`, every cached root tree equals the one rebuilt from the
//!   changes alone, so a bad cache cannot hide.
//!
//! It reads only, apart from `recompute`, which rebuilds trees (content
//! addressed, so identical to what is stored when all is well). It reports
//! every problem it finds, up to a limit, instead of stopping at the first.

use std::collections::{HashMap, HashSet};
use std::fmt;

use graftwood_core::{BlobId, ChangesetId, RepoId, TreeEntry, TreeId};
use graftwood_store::{
    AncestryIndex, BlobStore, ChangesetLog, GitCommitMap, GitOid, MetaStore, RefStore, TreeStore,
};

use crate::{Server, ServerError};

const PAGE: usize = 1000;

#[derive(Clone, Debug)]
pub struct FsckOptions {
    /// Read every blob and check its content against its ID.
    pub verify_blobs: bool,
    /// Rebuild every root tree from the changes and compare it with the
    /// cached one.
    pub recompute: bool,
    /// Stop collecting problems after this many (the count continues).
    pub max_problems: usize,
}

impl Default for FsckOptions {
    fn default() -> Self {
        Self {
            verify_blobs: false,
            recompute: false,
            max_problems: 1000,
        }
    }
}

/// One thing wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// A changeset in the log cannot be read or does not match its ID.
    BadChangeset { id: ChangesetId, why: String },
    /// A changeset names a parent that is not in the log.
    MissingParent {
        child: ChangesetId,
        parent: ChangesetId,
    },
    /// The ancestry index disagrees with the changeset.
    BadAncestry { id: ChangesetId, why: String },
    /// A ref, or a value a ref once had, names a changeset that is not there.
    DanglingRef { name: String, target: ChangesetId },
    /// A changeset's root tree could not be built.
    NoRootTree { id: ChangesetId, why: String },
    /// The cached root tree differs from the one the changes produce.
    WrongRootTree {
        id: ChangesetId,
        cached: TreeId,
        actual: TreeId,
    },
    /// A tree that something refers to is missing or does not match its ID.
    BadTree { id: TreeId, why: String },
    /// A blob that a tree refers to is missing.
    MissingBlob { id: BlobId },
    /// A blob's content does not match its ID.
    BadBlob { id: BlobId, why: String },
    /// A git commit mapping names a changeset that is not in the log.
    DanglingGitMapping { git: GitOid, changeset: ChangesetId },
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadChangeset { id, why } => write!(f, "changeset {id}: {why}"),
            Self::MissingParent { child, parent } => {
                write!(f, "changeset {child}: parent {parent} is not in the log")
            }
            Self::BadAncestry { id, why } => write!(f, "changeset {id}: ancestry index: {why}"),
            Self::DanglingRef { name, target } => {
                write!(
                    f,
                    "ref {name} names changeset {target}, which is not in the log"
                )
            }
            Self::NoRootTree { id, why } => {
                write!(f, "changeset {id}: its files cannot be built: {why}")
            }
            Self::WrongRootTree { id, cached, actual } => write!(
                f,
                "changeset {id}: cached root tree {cached} but its changes give {actual}"
            ),
            Self::BadTree { id, why } => write!(f, "tree {id}: {why}"),
            Self::MissingBlob { id } => write!(f, "blob {id} is missing"),
            Self::BadBlob { id, why } => write!(f, "blob {id}: {why}"),
            Self::DanglingGitMapping { git, changeset } => write!(
                f,
                "the mapping for git commit {git} names changeset {changeset}, which is not in the log"
            ),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FsckReport {
    pub changesets: u64,
    pub trees: u64,
    pub blobs: u64,
    /// Blobs whose content was read and checked (with `verify_blobs`).
    pub blobs_verified: u64,
    /// The first problems found, up to `max_problems`.
    pub problems: Vec<Problem>,
    /// How many there were in all.
    pub problem_count: u64,
}

impl FsckReport {
    pub fn is_clean(&self) -> bool {
        self.problem_count == 0
    }

    fn add(&mut self, limit: usize, problem: Problem) {
        self.problem_count += 1;
        if self.problems.len() < limit {
            self.problems.push(problem);
        }
    }
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Check one repository.
    pub fn check_integrity(
        &self,
        repo: &RepoId,
        opts: &FsckOptions,
    ) -> Result<FsckReport, ServerError> {
        let meta = self.meta();
        let mut report = FsckReport::default();
        let limit = opts.max_problems;

        // Changesets, in log order.
        let mut ids: Vec<ChangesetId> = Vec::new();
        let mut present: HashSet<ChangesetId> = HashSet::new();
        let mut after = 0;
        loop {
            let page = ChangesetLog::scan(meta, repo, after, PAGE)?;
            let Some(last) = page.last() else { break };
            after = last.seq;
            for entry in page {
                present.insert(entry.id);
                ids.push(entry.id);
            }
        }
        report.changesets = ids.len() as u64;

        // Git commit mappings must point at changesets that exist.
        for (git, changeset) in GitCommitMap::git_mappings(meta, repo)? {
            if !present.contains(&changeset) {
                report.add(limit, Problem::DanglingGitMapping { git, changeset });
            }
        }

        let mut fresh_roots: HashMap<ChangesetId, TreeId> = HashMap::new();
        let mut roots: Vec<(ChangesetId, TreeId)> = Vec::new();
        for id in &ids {
            let changeset = match ChangesetLog::get(meta, repo, id) {
                Ok(Some(cs)) => cs,
                Ok(None) => {
                    report.add(
                        limit,
                        Problem::BadChangeset {
                            id: *id,
                            why: "listed but not readable".into(),
                        },
                    );
                    continue;
                }
                Err(e) => {
                    report.add(
                        limit,
                        Problem::BadChangeset {
                            id: *id,
                            why: e.to_string(),
                        },
                    );
                    continue;
                }
            };
            for parent in changeset.parents() {
                if !present.contains(parent) {
                    report.add(
                        limit,
                        Problem::MissingParent {
                            child: *id,
                            parent: *parent,
                        },
                    );
                }
            }
            // The index must agree with the changeset.
            match AncestryIndex::parents(meta, repo, id) {
                Ok(Some(stored)) if stored == changeset.parents() => {}
                Ok(other) => report.add(
                    limit,
                    Problem::BadAncestry {
                        id: *id,
                        why: format!("stored parents {other:?} differ from the changeset's"),
                    },
                ),
                Err(e) => report.add(
                    limit,
                    Problem::BadAncestry {
                        id: *id,
                        why: e.to_string(),
                    },
                ),
            }
            let mut generation = 0;
            for parent in changeset.parents() {
                if let Ok(Some(g)) = AncestryIndex::generation(meta, repo, parent) {
                    generation = generation.max(g);
                }
            }
            match AncestryIndex::generation(meta, repo, id) {
                Ok(Some(g)) if g == generation + 1 => {}
                other => report.add(
                    limit,
                    Problem::BadAncestry {
                        id: *id,
                        why: format!("generation {other:?}, expected {}", generation + 1),
                    },
                ),
            }

            // Its root tree.
            if opts.recompute {
                let base = changeset
                    .first_parent()
                    .and_then(|p| fresh_roots.get(p).copied());
                if changeset.first_parent().is_some() && base.is_none() {
                    continue; // its parent was already reported
                }
                match self.apply_changes(repo, base, changeset.changes()) {
                    Ok(actual) => {
                        fresh_roots.insert(*id, actual);
                        if let Ok(Some(cached)) = self.cached_root(repo, id)
                            && cached != actual
                        {
                            report.add(
                                limit,
                                Problem::WrongRootTree {
                                    id: *id,
                                    cached,
                                    actual,
                                },
                            );
                        }
                        roots.push((*id, actual));
                    }
                    Err(e) => report.add(
                        limit,
                        Problem::NoRootTree {
                            id: *id,
                            why: e.to_string(),
                        },
                    ),
                }
            } else {
                match self.tree_at(repo, id) {
                    Ok(root) => roots.push((*id, root)),
                    Err(e) => report.add(
                        limit,
                        Problem::NoRootTree {
                            id: *id,
                            why: e.to_string(),
                        },
                    ),
                }
            }
        }

        // Refs, and every value a ref has had.
        for (name, target) in RefStore::list(meta, repo)? {
            if !present.contains(&target) {
                report.add(
                    limit,
                    Problem::DanglingRef {
                        name: name.to_string(),
                        target,
                    },
                );
            }
        }
        let mut after = 0;
        loop {
            let page = RefStore::ref_updates(meta, repo, after, PAGE)?;
            let Some(last) = page.last() else { break };
            after = last.seq;
            for update in page {
                if let Some(target) = update.new
                    && !present.contains(&target)
                {
                    report.add(
                        limit,
                        Problem::DanglingRef {
                            name: update.name.to_string(),
                            target,
                        },
                    );
                }
            }
        }

        // Trees and blobs.
        let mut seen_trees: HashSet<TreeId> = HashSet::new();
        let mut seen_blobs: HashSet<BlobId> = HashSet::new();
        for (_, root) in &roots {
            let mut stack = vec![*root];
            while let Some(id) = stack.pop() {
                if !seen_trees.insert(id) {
                    continue;
                }
                let tree = match TreeStore::get_tree(meta, repo, &id) {
                    Ok(Some(tree)) => tree,
                    Ok(None) => {
                        report.add(
                            limit,
                            Problem::BadTree {
                                id,
                                why: "missing".into(),
                            },
                        );
                        continue;
                    }
                    Err(e) => {
                        report.add(
                            limit,
                            Problem::BadTree {
                                id,
                                why: e.to_string(),
                            },
                        );
                        continue;
                    }
                };
                for (_, entry) in tree.iter() {
                    match entry {
                        TreeEntry::Dir(sub) => stack.push(*sub),
                        TreeEntry::File { blob, .. } => {
                            if !seen_blobs.insert(*blob) {
                                continue;
                            }
                            if opts.verify_blobs {
                                match self.blobs().get(repo, blob) {
                                    Ok(Some(_)) => report.blobs_verified += 1,
                                    Ok(None) => {
                                        report.add(limit, Problem::MissingBlob { id: *blob })
                                    }
                                    Err(e) => report.add(
                                        limit,
                                        Problem::BadBlob {
                                            id: *blob,
                                            why: e.to_string(),
                                        },
                                    ),
                                }
                            } else {
                                match self.blobs().contains(repo, blob) {
                                    Ok(true) => {}
                                    Ok(false) => {
                                        report.add(limit, Problem::MissingBlob { id: *blob })
                                    }
                                    Err(e) => report.add(
                                        limit,
                                        Problem::BadBlob {
                                            id: *blob,
                                            why: e.to_string(),
                                        },
                                    ),
                                }
                            }
                        }
                    }
                }
            }
        }
        report.trees = seen_trees.len() as u64;
        report.blobs = seen_blobs.len() as u64;
        Ok(report)
    }
}
