//! An in-memory store implementing every trait.
//!
//! Nothing here survives the process. It is the reference implementation of
//! the contract (the other backends are checked against the same conformance
//! suite) and the store to use in tests of everything above this crate.
//!
//! One mutex guards all data, so every operation is atomic with respect to the
//! others. Changesets are kept as their canonical encoding and verified when
//! read, exactly as a durable backend would.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Mutex, MutexGuard};

use graftwood_core::integrity::{verify_changeset, verify_tree};
use graftwood_core::{BlobId, Changeset, ChangesetId, RefName, RepoId, Tree, TreeId};

use crate::{
    AncestryIndex, Appended, BlobStore, CasOutcome, ChangesetLog, DerivedStore, GitCommitMap,
    GitOid, LogEntry, RefStore, RefUpdate, StoreError, TreeStore, validate_derived_kind,
};

#[derive(Default)]
struct StoredChangeset {
    encoded: Vec<u8>,
    seq: u64,
    generation: u64,
    parents: Vec<ChangesetId>,
    created_at: u64,
}

#[derive(Default)]
struct RepoData {
    blobs: HashMap<BlobId, Vec<u8>>,
    blob_times: HashMap<BlobId, u64>,
    tree_times: HashMap<TreeId, u64>,
    changesets: HashMap<ChangesetId, StoredChangeset>,
    /// Changeset IDs in append order. Entry `i` has sequence number `i + 1`.
    log: Vec<ChangesetId>,
    refs: BTreeMap<RefName, ChangesetId>,
    ref_log: Vec<RefUpdate>,
    derived: HashMap<(String, u32, ChangesetId), Vec<u8>>,
    trees: HashMap<TreeId, Vec<u8>>,
    placements: HashMap<(crate::ObjectKind, [u8; 32]), std::collections::BTreeSet<String>>,
    git_commits: BTreeMap<GitOid, ChangesetId>,
    git_commits_by_changeset: BTreeMap<ChangesetId, BTreeSet<GitOid>>,
}

/// A store that keeps everything in memory.
#[derive(Default)]
pub struct MemoryStore {
    repos: Mutex<HashMap<RepoId, RepoData>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<RepoId, RepoData>> {
        self.repos.lock().expect("memory store lock poisoned")
    }

    /// Run `f` on the repository's data, creating it if needed.
    fn with_repo<T>(&self, repo: &RepoId, f: impl FnOnce(&mut RepoData) -> T) -> T {
        let mut repos = self.lock();
        f(repos.entry(repo.clone()).or_default())
    }

    /// Run `f` on the repository's data if it exists, without creating it.
    fn read_repo<T>(&self, repo: &RepoId, f: impl FnOnce(&RepoData) -> T) -> Option<T> {
        self.lock().get(repo).map(f)
    }
}

impl BlobStore for MemoryStore {
    fn put_frame(&self, repo: &RepoId, id: &BlobId, frame: &[u8]) -> Result<(), StoreError> {
        self.with_repo(repo, |data| {
            data.blobs.entry(*id).or_insert_with(|| frame.to_vec());
            data.blob_times.insert(*id, crate::unix_now());
        });
        Ok(())
    }

    fn can_sweep(&self) -> bool {
        true
    }

    fn touch(&self, repo: &RepoId, id: &BlobId) -> Result<(), StoreError> {
        self.with_repo(repo, |data| {
            if data.blobs.contains_key(id) {
                data.blob_times.insert(*id, crate::unix_now());
            }
        });
        Ok(())
    }

    fn list_blobs(
        &self,
        repo: &RepoId,
        after: Option<&BlobId>,
        limit: usize,
    ) -> Result<Vec<crate::BlobEntry>, StoreError> {
        Ok(self
            .read_repo(repo, |data| {
                let mut all: Vec<_> = data
                    .blobs
                    .iter()
                    .filter(|(id, _)| after.is_none_or(|a| id.as_bytes() > a.as_bytes()))
                    .map(|(id, frame)| crate::BlobEntry {
                        id: *id,
                        stored_at: data.blob_times.get(id).copied().unwrap_or(0),
                        size: frame.len() as u64,
                    })
                    .collect();
                all.sort_by_key(|e| *e.id.as_bytes());
                all.truncate(limit);
                all
            })
            .unwrap_or_default())
    }

    fn delete_blob(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError> {
        Ok(self.with_repo(repo, |data| {
            data.blob_times.remove(id);
            data.blobs.remove(id).is_some()
        }))
    }

    fn get_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, StoreError> {
        Ok(self
            .read_repo(repo, |data| data.blobs.get(id).cloned())
            .flatten())
    }

    fn contains(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError> {
        Ok(self
            .read_repo(repo, |data| data.blobs.contains_key(id))
            .unwrap_or(false))
    }
}

impl ChangesetLog for MemoryStore {
    fn append(&self, repo: &RepoId, changeset: &Changeset) -> Result<Appended, StoreError> {
        let id = changeset.id();
        self.with_repo(repo, |data| {
            if let Some(existing) = data.changesets.get(&id) {
                return Ok(Appended {
                    entry: LogEntry {
                        seq: existing.seq,
                        id,
                    },
                    is_new: false,
                });
            }

            let mut generation = 0;
            for parent in changeset.parents() {
                let stored = data
                    .changesets
                    .get(parent)
                    .ok_or(StoreError::MissingParent(*parent))?;
                generation = generation.max(stored.generation);
            }

            let seq = data.log.len() as u64 + 1;
            data.log.push(id);
            data.changesets.insert(
                id,
                StoredChangeset {
                    encoded: changeset.encode(),
                    seq,
                    generation: generation + 1,
                    parents: changeset.parents().to_vec(),
                    created_at: crate::unix_now(),
                },
            );
            Ok(Appended {
                entry: LogEntry { seq, id },
                is_new: true,
            })
        })
    }

    fn get(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, StoreError> {
        let encoded = self
            .read_repo(repo, |data| {
                data.changesets.get(id).map(|stored| stored.encoded.clone())
            })
            .flatten();
        match encoded {
            Some(bytes) => Ok(Some(verify_changeset(id, &bytes)?)),
            None => Ok(None),
        }
    }

    fn contains(&self, repo: &RepoId, id: &ChangesetId) -> Result<bool, StoreError> {
        Ok(self
            .read_repo(repo, |data| data.changesets.contains_key(id))
            .unwrap_or(false))
    }

    fn scan(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<LogEntry>, StoreError> {
        Ok(self
            .read_repo(repo, |data| {
                let start = usize::try_from(after_seq).unwrap_or(usize::MAX);
                data.log
                    .iter()
                    .enumerate()
                    .skip(start)
                    // A collected changeset leaves a gap in the sequence.
                    .filter(|(_, id)| data.changesets.contains_key(id))
                    .take(limit)
                    .map(|(i, id)| LogEntry {
                        seq: i as u64 + 1,
                        id: *id,
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
}

impl AncestryIndex for MemoryStore {
    fn generation(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<u64>, StoreError> {
        Ok(self
            .read_repo(repo, |data| data.changesets.get(id).map(|s| s.generation))
            .flatten())
    }

    fn parents(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Option<Vec<ChangesetId>>, StoreError> {
        Ok(self
            .read_repo(repo, |data| {
                data.changesets.get(id).map(|stored| stored.parents.clone())
            })
            .flatten())
    }
}

impl RefStore for MemoryStore {
    fn get(&self, repo: &RepoId, name: &RefName) -> Result<Option<ChangesetId>, StoreError> {
        Ok(self
            .read_repo(repo, |data| data.refs.get(name).copied())
            .flatten())
    }

    fn list(&self, repo: &RepoId) -> Result<Vec<(RefName, ChangesetId)>, StoreError> {
        Ok(self
            .read_repo(repo, |data| {
                data.refs.iter().map(|(n, id)| (n.clone(), *id)).collect()
            })
            .unwrap_or_default())
    }

    fn compare_and_swap(
        &self,
        repo: &RepoId,
        name: &RefName,
        expected: Option<ChangesetId>,
        new: Option<ChangesetId>,
    ) -> Result<CasOutcome, StoreError> {
        self.with_repo(repo, |data| {
            let current = data.refs.get(name).copied();
            if current != expected {
                return Ok(CasOutcome::Mismatch { current });
            }
            if current == new {
                return Ok(CasOutcome::Unchanged);
            }
            match new {
                Some(id) => data.refs.insert(name.clone(), id),
                None => data.refs.remove(name),
            };
            let seq = data.ref_log.len() as u64 + 1;
            data.ref_log.push(RefUpdate {
                seq,
                name: name.clone(),
                old: current,
                new,
            });
            Ok(CasOutcome::Updated { seq })
        })
    }

    fn ref_updates(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<RefUpdate>, StoreError> {
        Ok(self
            .read_repo(repo, |data| {
                let start = usize::try_from(after_seq).unwrap_or(usize::MAX);
                data.ref_log
                    .iter()
                    .skip(start)
                    .take(limit)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default())
    }
}

impl DerivedStore for MemoryStore {
    fn get(
        &self,
        repo: &RepoId,
        kind: &str,
        version: u32,
        id: &ChangesetId,
    ) -> Result<Option<Vec<u8>>, StoreError> {
        validate_derived_kind(kind)?;
        Ok(self
            .read_repo(repo, |data| {
                data.derived.get(&(kind.to_owned(), version, *id)).cloned()
            })
            .flatten())
    }

    fn put(
        &self,
        repo: &RepoId,
        kind: &str,
        version: u32,
        id: &ChangesetId,
        value: &[u8],
    ) -> Result<(), StoreError> {
        validate_derived_kind(kind)?;
        self.with_repo(repo, |data| {
            data.derived
                .insert((kind.to_owned(), version, *id), value.to_vec());
        });
        Ok(())
    }
}

impl crate::PlacementStore for MemoryStore {
    fn add_placements(
        &self,
        repo: &RepoId,
        placements: &[crate::Placement],
    ) -> Result<(), StoreError> {
        self.with_repo(repo, |data| {
            for p in placements {
                data.placements
                    .entry((p.kind, p.id))
                    .or_default()
                    .insert(p.path.clone());
            }
        });
        Ok(())
    }

    fn placements(
        &self,
        repo: &RepoId,
        kind: crate::ObjectKind,
        id: &[u8; 32],
    ) -> Result<Vec<String>, StoreError> {
        Ok(self
            .read_repo(repo, |data| {
                data.placements
                    .get(&(kind, *id))
                    .map(|set| set.iter().cloned().collect())
            })
            .flatten()
            .unwrap_or_default())
    }
}

impl TreeStore for MemoryStore {
    fn put_tree(&self, repo: &RepoId, tree: &Tree) -> Result<TreeId, StoreError> {
        let id = tree.id();
        self.with_repo(repo, |data| {
            data.trees.entry(id).or_insert_with(|| tree.encode());
            data.tree_times.insert(id, crate::unix_now());
        });
        Ok(id)
    }

    fn get_tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, StoreError> {
        let encoded = self
            .read_repo(repo, |data| data.trees.get(id).cloned())
            .flatten();
        match encoded {
            Some(bytes) => Ok(Some(verify_tree(id, &bytes)?)),
            None => Ok(None),
        }
    }

    fn contains_tree(&self, repo: &RepoId, id: &TreeId) -> Result<bool, StoreError> {
        Ok(self
            .read_repo(repo, |data| data.trees.contains_key(id))
            .unwrap_or(false))
    }
}

impl GitCommitMap for MemoryStore {
    fn record_git_commit(
        &self,
        repo: &RepoId,
        git: GitOid,
        changeset: ChangesetId,
    ) -> Result<(), StoreError> {
        self.with_repo(repo, |data| {
            if let Some(existing) = data.git_commits.get(&git) {
                if *existing != changeset {
                    return Err(StoreError::GitMappingConflict {
                        git,
                        existing: *existing,
                    });
                }
                return Ok(());
            }
            data.git_commits.insert(git, changeset);
            data.git_commits_by_changeset
                .entry(changeset)
                .or_default()
                .insert(git);
            Ok(())
        })
    }

    fn changeset_for_git_commit(
        &self,
        repo: &RepoId,
        git: &GitOid,
    ) -> Result<Option<ChangesetId>, StoreError> {
        Ok(self
            .read_repo(repo, |data| data.git_commits.get(git).copied())
            .flatten())
    }

    fn git_commit_for_changeset(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<GitOid>, StoreError> {
        Ok(self
            .git_commits_for_changeset(repo, changeset)?
            .into_iter()
            .next())
    }

    fn git_commits_for_changeset(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Vec<GitOid>, StoreError> {
        Ok(self
            .read_repo(repo, |data| {
                data.git_commits_by_changeset
                    .get(changeset)
                    .map(|oids| oids.iter().copied().collect())
            })
            .flatten()
            .unwrap_or_default())
    }

    fn forget_changeset(&self, repo: &RepoId, changeset: &ChangesetId) -> Result<(), StoreError> {
        self.with_repo(repo, |data| {
            if let Some(oids) = data.git_commits_by_changeset.remove(changeset) {
                for oid in oids {
                    data.git_commits.remove(&oid);
                }
            }
            Ok(())
        })
    }

    fn git_mappings(&self, repo: &RepoId) -> Result<Vec<(GitOid, ChangesetId)>, StoreError> {
        Ok(self
            .read_repo(repo, |data| {
                data.git_commits
                    .iter()
                    .map(|(oid, changeset)| (*oid, *changeset))
                    .collect()
            })
            .unwrap_or_default())
    }
}

impl crate::Reclaim for MemoryStore {
    fn changeset_ages(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<(LogEntry, u64)>, StoreError> {
        Ok(self
            .read_repo(repo, |data| {
                let start = usize::try_from(after_seq).unwrap_or(usize::MAX);
                data.log
                    .iter()
                    .enumerate()
                    .skip(start)
                    .filter_map(|(i, id)| {
                        data.changesets.get(id).map(|s| {
                            (
                                LogEntry {
                                    seq: i as u64 + 1,
                                    id: *id,
                                },
                                s.created_at,
                            )
                        })
                    })
                    .take(limit)
                    .collect()
            })
            .unwrap_or_default())
    }

    fn delete_changesets(&self, repo: &RepoId, ids: &[ChangesetId]) -> Result<u64, StoreError> {
        Ok(self.with_repo(repo, |data| {
            let mut removed = 0;
            for id in ids {
                if data.changesets.remove(id).is_some() {
                    removed += 1;
                }
            }
            data.derived.retain(|(_, _, cid), _| !ids.contains(cid));
            removed
        }))
    }

    fn list_trees(
        &self,
        repo: &RepoId,
        after: Option<&TreeId>,
        limit: usize,
    ) -> Result<Vec<(TreeId, u64)>, StoreError> {
        Ok(self
            .read_repo(repo, |data| {
                let mut all: Vec<_> = data
                    .trees
                    .keys()
                    .filter(|id| after.is_none_or(|a| id.as_bytes() > a.as_bytes()))
                    .map(|id| (*id, data.tree_times.get(id).copied().unwrap_or(0)))
                    .collect();
                all.sort_by_key(|(id, _)| *id.as_bytes());
                all.truncate(limit);
                all
            })
            .unwrap_or_default())
    }

    fn delete_trees(&self, repo: &RepoId, ids: &[TreeId]) -> Result<u64, StoreError> {
        Ok(self.with_repo(repo, |data| {
            ids.iter()
                .filter(|id| {
                    data.tree_times.remove(id);
                    data.trees.remove(id).is_some()
                })
                .count() as u64
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conformance;

    #[test]
    fn blob_store_conforms() {
        conformance::blob_store(MemoryStore::new);
    }

    #[test]
    fn blob_sweep_conforms() {
        conformance::blob_sweep(MemoryStore::new);
    }

    #[test]
    fn reclaim_conforms() {
        conformance::reclaim(MemoryStore::new);
    }

    #[test]
    fn changeset_log_conforms() {
        conformance::changeset_log(MemoryStore::new);
    }

    #[test]
    fn ancestry_index_conforms() {
        conformance::ancestry_index(MemoryStore::new);
    }

    #[test]
    fn ref_store_conforms() {
        conformance::ref_store(MemoryStore::new);
    }

    #[test]
    fn derived_store_conforms() {
        conformance::derived_store(MemoryStore::new);
    }

    #[test]
    fn placement_store_conforms() {
        conformance::placement_store(MemoryStore::new);
    }

    #[test]
    fn tree_store_conforms() {
        conformance::tree_store(MemoryStore::new);
    }

    #[test]
    fn git_commit_map_conforms() {
        conformance::git_commit_map(MemoryStore::new);
    }

    #[test]
    fn reads_do_not_create_repositories() {
        let store = MemoryStore::new();
        let repo = RepoId::new("ghost").unwrap();
        assert!(!BlobStore::contains(&store, &repo, &BlobId::of(b"x")).unwrap());
        assert!(store.scan(&repo, 0, 10).unwrap().is_empty());
        assert!(store.lock().is_empty());
    }
}
