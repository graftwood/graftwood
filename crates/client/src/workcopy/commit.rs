//! Committing a working copy (task 5.8, ADR 0036).
//!
//! The client uploads the content the server lacks and asks the server to
//! create a changeset naming it. There is no push: the server makes the
//! changeset, and nothing else about the repository changes until it is landed.
//! What is committed is the working copy's difference from its base, so work
//! in a sparse working copy commits only what it holds, and the rest of the
//! repository is carried over by the server.
//!
//! A commit that might have been lost (the connection dropped before the
//! answer) can be repeated safely. The changeset's identity includes its
//! timestamp, so the timestamp chosen for an attempt is remembered, and a
//! repeat of the same commit reuses it and gets back the same changeset
//! (ADR 0016).

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RepoPath};
use graftwood_proto::{CreatedChangeset, NewChangeset};

use super::scan::{Probe, WorkChange, now_ns, probe, read_content};
use super::state::{TrackedFile, WorkingCopy};
use super::{Result, WorkError};
use crate::Client;

/// What to commit and how to describe it.
#[derive(Clone, Debug)]
pub struct CommitSpec {
    pub message: String,
    pub author: String,
    /// Commit only these paths (files, or directories for everything under
    /// them). `None` commits every change. Naming a file that is ignored adds
    /// it, which is the way to commit one on purpose.
    pub paths: Option<Vec<String>>,
    pub allow_empty: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Committed {
    pub changeset: CreatedChangeset,
    /// The paths in the commit, with what happened to each.
    pub changes: Vec<WorkChange>,
}

fn within(path: &str, selection: &str) -> bool {
    let selection = selection.trim_matches('/');
    path == selection || path.starts_with(&format!("{selection}/"))
}

impl WorkingCopy {
    /// The timestamp to give an attempt at committing exactly this: the one
    /// used last time for the same content if there was a last time.
    fn attempt_timestamp(&self, key: &str) -> Result<i64> {
        if let Some(raw) = self.meta("pending_commit")? {
            let text = String::from_utf8_lossy(&raw).into_owned();
            if let Some((k, ts)) = text.rsplit_once(' ')
                && k == key
                && let Ok(ts) = ts.parse::<i64>()
            {
                return Ok(ts);
            }
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        self.set_meta("pending_commit", format!("{key} {ts}").as_bytes())?;
        Ok(ts)
    }

    /// Create a changeset from the working copy's changes and make it the
    /// new base.
    pub fn commit(&mut self, client: &mut Client, spec: &CommitSpec) -> Result<Committed> {
        let repo = self.repo()?;
        let base = self
            .base()?
            .ok_or_else(|| WorkError::Refused("this working copy has no base yet".into()))?;
        if !self.conflicted()?.is_empty() {
            return Err(WorkError::Refused(format!(
                "there are unresolved conflicts in {}; resolve them first",
                self.conflicted()?.join(", ")
            )));
        }
        if spec.message.trim().is_empty() {
            return Err(WorkError::Refused("a commit needs a message".into()));
        }

        // Naming paths limits the scan to them: committing one file of a big
        // working copy must not read all the others.
        let status = match &spec.paths {
            None => self.status()?,
            Some(selected) => self.status_within(selected)?,
        };
        let mut changes: Vec<WorkChange> = match &spec.paths {
            None => status.changes,
            Some(selected) => status
                .changes
                .into_iter()
                .filter(|c| selected.iter().any(|s| within(c.path(), s)))
                .collect(),
        };
        // Naming an ignored (so otherwise unseen) file brings it in.
        if let Some(selected) = &spec.paths {
            for name in selected {
                let rel = name.trim_matches('/');
                if rel.is_empty()
                    || changes.iter().any(|c| c.path() == rel)
                    || rel.starts_with(".gw")
                {
                    continue;
                }
                if self.tracked_within(rel)?.iter().any(|t| t.path == rel) {
                    continue;
                }
                if let Probe::File(disk) = probe(&self.root.join(rel))? {
                    let content = read_content(&self.root.join(rel), disk.mode)?;
                    changes.push(WorkChange::Added {
                        path: rel.to_owned(),
                        blob: BlobId::of(&content),
                        mode: disk.mode,
                    });
                }
            }
            changes.sort_by(|a, b| a.path().cmp(b.path()));
        }
        if changes.is_empty() && !spec.allow_empty {
            return Err(WorkError::Refused("there is nothing to commit".into()));
        }

        // Read each file once, now, so the changes name exactly the content
        // that will be uploaded.
        let mut wire: Vec<Change> = Vec::new();
        let mut uploads: Vec<(BlobId, std::path::PathBuf, FileMode)> = Vec::new();
        let mut recorded: Vec<WorkChange> = Vec::new();
        for change in &changes {
            match change {
                WorkChange::Deleted { path } => {
                    wire.push(Change::Delete {
                        path: repo_path(path)?,
                    });
                    recorded.push(change.clone());
                }
                WorkChange::Added { path, mode, .. } | WorkChange::Modified { path, mode, .. } => {
                    let abs = self.root.join(path);
                    let content = read_content(&abs, *mode)?;
                    let blob = BlobId::of(&content);
                    wire.push(Change::Upsert {
                        path: repo_path(path)?,
                        blob,
                        mode: *mode,
                    });
                    uploads.push((blob, abs, *mode));
                    recorded.push(match change {
                        WorkChange::Added { .. } => WorkChange::Added {
                            path: path.clone(),
                            blob,
                            mode: *mode,
                        },
                        _ => WorkChange::Modified {
                            path: path.clone(),
                            blob,
                            mode: *mode,
                        },
                    });
                }
            }
        }

        // Upload only what the server lacks.
        let mut ids: Vec<BlobId> = uploads
            .iter()
            .map(|(b, _, _)| *b)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        ids.sort();
        let mut missing: HashSet<BlobId> = HashSet::new();
        for chunk in ids.chunks(10_000) {
            missing.extend(client.missing_blobs(&repo, chunk)?);
        }
        let mut sent: HashSet<BlobId> = HashSet::new();
        // Send what the server lacks in batches, so a commit of many files
        // makes few requests and the server syncs once per batch.
        let mut pending: Vec<Vec<u8>> = Vec::new();
        let mut pending_bytes = 0usize;
        for (blob, abs, mode) in &uploads {
            if !missing.contains(blob) || !sent.insert(*blob) {
                continue;
            }
            let content = read_content(abs, *mode)?;
            if BlobId::of(&content) != *blob {
                return Err(WorkError::Refused(format!(
                    "{} changed while it was being committed; run the commit again",
                    abs.display()
                )));
            }
            pending_bytes += content.len();
            pending.push(content);
            if pending_bytes >= 8 << 20 {
                let refs: Vec<&[u8]> = pending.iter().map(Vec::as_slice).collect();
                client.upload_blobs(&repo, &refs)?;
                pending.clear();
                pending_bytes = 0;
            }
        }
        if !pending.is_empty() {
            let refs: Vec<&[u8]> = pending.iter().map(Vec::as_slice).collect();
            client.upload_blobs(&repo, &refs)?;
        }

        let key = {
            let mut text = format!("{base}|{}|{}|", spec.author, spec.message);
            for c in &wire {
                match c {
                    Change::Upsert { path, blob, mode } => {
                        text.push_str(&format!("U {path} {blob} {mode:?};"))
                    }
                    Change::Delete { path } => text.push_str(&format!("D {path};")),
                }
            }
            BlobId::of(text.as_bytes()).to_hex()
        };
        let timestamp = self.attempt_timestamp(&key)?;
        let created = client.create_changeset(
            &repo,
            NewChangeset {
                parents: vec![base],
                changes: wire,
                author: spec.author.clone(),
                message: spec.message.clone(),
                timestamp_secs: timestamp,
            },
        )?;
        let tree = client.get_root_tree(&repo, &created.id)?.ok_or_else(|| {
            WorkError::State("the server created a changeset it cannot show a tree for".into())
        })?;
        self.record_commit(&created.id, &tree, &recorded)?;
        Ok(Committed {
            changeset: created,
            changes: recorded,
        })
    }

    /// Make `new_base` the base and record the committed files as they are
    /// now, in one step.
    fn record_commit(
        &mut self,
        new_base: &ChangesetId,
        tree: &graftwood_core::TreeId,
        committed: &[WorkChange],
    ) -> Result<()> {
        let mut rows: Vec<TrackedFile> = Vec::new();
        let mut gone: Vec<&str> = Vec::new();
        for change in committed {
            match change {
                WorkChange::Deleted { path } => gone.push(path),
                WorkChange::Added { path, blob, mode }
                | WorkChange::Modified { path, blob, mode } => {
                    // What the file looks like now is what was committed,
                    // unless it changed again since, in which case the stat
                    // will not match and the next status reads it.
                    let (size, mtime_ns) = match probe(&self.root.join(path))? {
                        Probe::File(d) => (d.size, d.mtime_ns),
                        _ => (0, 0),
                    };
                    rows.push(TrackedFile {
                        path: path.clone(),
                        blob: *blob,
                        mode: *mode,
                        size,
                        mtime_ns,
                        recorded_ns: now_ns(),
                    });
                }
            }
        }
        self.transaction(|tx| {
            for row in &rows {
                tx.upsert(row)?;
            }
            for path in &gone {
                tx.remove(path)?;
            }
            tx.set_meta("base", new_base.as_bytes())?;
            tx.set_meta("base_tree", tree.as_bytes())?;
            tx.set_meta("pending_commit", b"")?;
            Ok(())
        })
    }

    /// Paths with unresolved conflicts from an update (task 5.9).
    pub fn conflicted(&self) -> Result<Vec<String>> {
        Ok(match self.meta("conflicts")? {
            None => Vec::new(),
            Some(v) => String::from_utf8_lossy(&v)
                .lines()
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect(),
        })
    }
}

fn repo_path(path: &str) -> Result<RepoPath> {
    RepoPath::new(path)
        .map_err(|e| WorkError::Refused(format!("{path:?} cannot be committed: {e}")))
}

#[cfg(test)]
mod tests {
    use graftwood_core::RepoId;

    use super::*;

    #[test]
    fn a_repeated_attempt_at_the_same_commit_reuses_its_timestamp() {
        let dir = tempfile::tempdir().unwrap();
        let wc = WorkingCopy::create(dir.path(), &RepoId::new("t").unwrap(), None).unwrap();
        let first = wc.attempt_timestamp("same content").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));
        assert_eq!(
            wc.attempt_timestamp("same content").unwrap(),
            first,
            "a retry gets the same identity"
        );
        let other = wc.attempt_timestamp("different content").unwrap();
        assert!(other > first, "a different commit gets a fresh timestamp");
        // The memory is of the latest attempt, and survives reopening.
        drop(wc);
        let wc = WorkingCopy::open(dir.path()).unwrap();
        assert_eq!(wc.attempt_timestamp("different content").unwrap(), other);
    }

    #[test]
    fn selections_match_files_and_directories_but_not_lookalikes() {
        assert!(within("docs/a.md", "docs"));
        assert!(within("docs/a.md", "docs/"));
        assert!(within("docs/a.md", "docs/a.md"));
        assert!(!within("docs2/a.md", "docs"));
        assert!(!within("docs", "docs/a.md"));
    }
}
