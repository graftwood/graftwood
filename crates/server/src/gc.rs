//! Garbage collection of what nothing refers to any more (task 8.4, ADR 0055).
//!
//! There are no packfiles to repack, but orphans still accumulate: blobs that
//! were uploaded and never used, and the changesets, trees and blobs of work
//! that was created and never landed. A collection is mark and sweep:
//!
//! 1. **Roots** are every ref and every changeset any ref has ever pointed
//!    at (the ref update log is an audit trail and webhooks replay it), so
//!    landed history is never collected, even if its release branch is gone.
//! 2. **Changesets** nobody can reach from a root, that are older than the
//!    retention period and are not the ancestor of a younger one, are
//!    removed with their derived data.
//! 3. **Live trees and blobs** are found by walking the root tree of every
//!    changeset that remains. Whatever else a store holds, and has not been
//!    written for longer than the grace period, is removed.
//!
//! Safe to run while the server is serving. Anything written after the run
//! began is younger than the grace period, which must be longer than a run
//! takes, so work in progress is never swept. Any inconsistency found while
//! marking (a tree that is missing) stops the run before it deletes anything.

use std::collections::HashSet;
use std::fmt;
use std::time::Duration;

use graftwood_core::{BlobId, ChangesetId, RepoId, TreeEntry, TreeId};
use graftwood_store::{
    AncestryIndex, BlobStore, MetaStore, Reclaim, RefStore, StoreError, TreeStore, unix_now,
};

use crate::{Server, ServerError};

const PAGE: usize = 1000;

/// What to collect and how carefully.
#[derive(Clone, Debug)]
pub struct GcOptions {
    /// An unlanded changeset is kept this long after it was created.
    pub unlanded_retention: Duration,
    /// A blob or tree nothing refers to is kept this long after it was last
    /// written. Longer than a collection takes.
    pub grace: Duration,
    /// Work out what would go and report it, removing nothing.
    pub dry_run: bool,
    /// Stop, deleting nothing, if more than this many trees and blobs are live
    /// (the marked sets are held in memory).
    pub max_marked: usize,
    /// The time to measure ages from, in Unix seconds.
    pub now: u64,
}

impl Default for GcOptions {
    fn default() -> Self {
        Self {
            unlanded_retention: Duration::from_secs(14 * 86_400),
            grace: Duration::from_secs(86_400),
            dry_run: false,
            max_marked: 10_000_000,
            now: unix_now(),
        }
    }
}

/// What a collection found, and removed unless it was a dry run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GcReport {
    pub dry_run: bool,
    pub changesets_kept: u64,
    pub changesets_removed: u64,
    pub trees_live: u64,
    pub trees_removed: u64,
    pub blobs_live: u64,
    pub blobs_removed: u64,
    pub blob_bytes_freed: u64,
    /// The blob store cannot list or delete, so blobs were left alone.
    pub blobs_skipped: bool,
}

#[derive(Debug)]
pub enum GcError {
    Server(ServerError),
    Store(StoreError),
    /// The run stopped before deleting anything, and why.
    Stopped(String),
}

impl fmt::Display for GcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server(e) => write!(f, "{e}"),
            Self::Store(e) => write!(f, "{e}"),
            Self::Stopped(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for GcError {}

impl From<ServerError> for GcError {
    fn from(e: ServerError) -> Self {
        Self::Server(e)
    }
}

impl From<StoreError> for GcError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl<B: BlobStore, M: MetaStore + Reclaim> Server<B, M> {
    /// Collect garbage in one repository.
    pub fn collect_garbage(&self, repo: &RepoId, opts: &GcOptions) -> Result<GcReport, GcError> {
        let meta = self.meta();
        let mut report = GcReport {
            dry_run: opts.dry_run,
            ..GcReport::default()
        };

        // Roots: every ref now, and every value any ref has ever had.
        let mut roots: Vec<ChangesetId> = RefStore::list(meta, repo)?
            .into_iter()
            .map(|(_, id)| id)
            .collect();
        let mut after = 0;
        loop {
            let page = RefStore::ref_updates(meta, repo, after, PAGE)?;
            let Some(last) = page.last() else { break };
            after = last.seq;
            roots.extend(page.iter().filter_map(|u| u.new));
        }
        let mut keep = self.ancestors_of(repo, roots)?;

        // Changesets in the log, with their ages.
        let mut all: Vec<(ChangesetId, u64)> = Vec::new();
        let mut after = 0;
        loop {
            let page = Reclaim::changeset_ages(meta, repo, after, PAGE)?;
            let Some((last, _)) = page.last() else { break };
            after = last.seq;
            all.extend(page.into_iter().map(|(e, created)| (e.id, created)));
        }
        // Unlanded changesets that are still young, and what they build on.
        let retention = opts.unlanded_retention.as_secs();
        let young: Vec<ChangesetId> = all
            .iter()
            .filter(|(id, created)| {
                !keep.contains(id) && created.saturating_add(retention) > opts.now
            })
            .map(|(id, _)| *id)
            .collect();
        keep.extend(self.ancestors_of(repo, young)?);
        let doomed: Vec<ChangesetId> = all
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| !keep.contains(id))
            .collect();
        report.changesets_kept = all.len() as u64 - doomed.len() as u64;
        report.changesets_removed = doomed.len() as u64;

        // Mark what the remaining changesets use. Nothing has been deleted
        // yet, so a failure here costs nothing.
        let mut live_trees: HashSet<TreeId> = HashSet::new();
        let mut live_blobs: HashSet<BlobId> = HashSet::new();
        for (id, _) in all.iter().filter(|(id, _)| keep.contains(id)) {
            let root = self.tree_at(repo, id)?;
            self.mark(
                repo,
                root,
                &mut live_trees,
                &mut live_blobs,
                opts.max_marked,
            )?;
        }
        report.trees_live = live_trees.len() as u64;
        report.blobs_live = live_blobs.len() as u64;

        // Sweep.
        if !opts.dry_run {
            for chunk in doomed.chunks(PAGE) {
                Reclaim::delete_changesets(meta, repo, chunk)?;
                for id in chunk {
                    meta.forget_changeset(repo, id)?;
                }
            }
        }
        let old = |written: u64| written.saturating_add(opts.grace.as_secs()) <= opts.now;

        let mut after: Option<TreeId> = None;
        loop {
            let page = Reclaim::list_trees(meta, repo, after.as_ref(), PAGE)?;
            let Some((last, _)) = page.last() else { break };
            after = Some(*last);
            let garbage: Vec<TreeId> = page
                .iter()
                .filter(|(id, written)| !live_trees.contains(id) && old(*written))
                .map(|(id, _)| *id)
                .collect();
            report.trees_removed += garbage.len() as u64;
            if !opts.dry_run {
                Reclaim::delete_trees(meta, repo, &garbage)?;
            }
        }

        if self.blobs().can_sweep() {
            let mut after: Option<BlobId> = None;
            loop {
                let page = self.blobs().list_blobs(repo, after.as_ref(), PAGE)?;
                let Some(last) = page.last() else { break };
                after = Some(last.id);
                for entry in page {
                    if live_blobs.contains(&entry.id) || !old(entry.stored_at) {
                        continue;
                    }
                    report.blobs_removed += 1;
                    report.blob_bytes_freed += entry.size;
                    if !opts.dry_run {
                        self.blobs().delete_blob(repo, &entry.id)?;
                    }
                }
            }
        } else {
            report.blobs_skipped = true;
        }
        Ok(report)
    }

    /// `starts` and every changeset they descend from.
    fn ancestors_of(
        &self,
        repo: &RepoId,
        starts: Vec<ChangesetId>,
    ) -> Result<HashSet<ChangesetId>, GcError> {
        let mut seen: HashSet<ChangesetId> = HashSet::new();
        let mut stack = starts;
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            match AncestryIndex::parents(self.meta(), repo, &id)? {
                Some(parents) => stack.extend(parents.into_iter().filter(|p| !seen.contains(p))),
                None => {
                    return Err(GcError::Stopped(format!(
                        "changeset {id} is named by a ref or a child but is not in the log; nothing was deleted"
                    )));
                }
            }
        }
        Ok(seen)
    }

    /// Add `root` and everything under it to the live sets.
    fn mark(
        &self,
        repo: &RepoId,
        root: TreeId,
        trees: &mut HashSet<TreeId>,
        blobs: &mut HashSet<BlobId>,
        limit: usize,
    ) -> Result<(), GcError> {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if !trees.insert(id) {
                continue;
            }
            if trees.len() + blobs.len() > limit {
                return Err(GcError::Stopped(format!(
                    "more than {limit} trees and blobs are live: raise gc.max_marked; nothing was deleted"
                )));
            }
            let tree =
                TreeStore::get_tree(self.meta(), repo, &id)?.ok_or(ServerError::MissingTree(id))?;
            for (_, entry) in tree.iter() {
                match entry {
                    TreeEntry::File { blob, .. } => {
                        blobs.insert(*blob);
                    }
                    TreeEntry::Dir(sub) => stack.push(*sub),
                }
            }
        }
        Ok(())
    }
}
