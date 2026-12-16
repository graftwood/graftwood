//! The cache tier's object reader: remember what the server says, ask it only
//! for what is not remembered (task 6.2, ADR 0043).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use graftwood_client::ClientError;
use graftwood_core::{BlobId, Changeset, ChangesetId, RepoId, Tree, TreeId};

use crate::handler::ObjectReader;
use crate::store::{Key, Lookup, MemoryStore, Value};
use crate::upstream::Upstream;

/// What has been done, for tests now and metrics later (task 6.7).
#[derive(Default)]
pub struct Counters {
    pub hits: AtomicU64,
    pub misses: AtomicU64,
    pub absent_hits: AtomicU64,
    pub upstream_requests: AtomicU64,
}

impl Counters {
    pub fn snapshot(&self) -> [u64; 4] {
        [
            self.hits.load(Ordering::Relaxed),
            self.misses.load(Ordering::Relaxed),
            self.absent_hits.load(Ordering::Relaxed),
            self.upstream_requests.load(Ordering::Relaxed),
        ]
    }
}

pub struct CachingReader<U> {
    upstream: U,
    store: MemoryStore,
    pub counters: Arc<Counters>,
}

impl<U: Upstream + 'static> CachingReader<U> {
    pub fn new(upstream: U, store: MemoryStore) -> Self {
        Self {
            upstream,
            store,
            counters: Arc::new(Counters::default()),
        }
    }

    pub fn store(&self) -> &MemoryStore {
        &self.store
    }

    /// Answer from memory, else ask the tier above once and remember the
    /// answer, including that there was none.
    fn read<T>(
        &self,
        key: Key,
        from_value: impl Fn(&Value) -> Option<T>,
        ask: impl FnOnce(&U) -> Result<Option<(T, Value)>, ClientError>,
    ) -> Result<Option<T>, ClientError> {
        match self.store.get(&key) {
            Lookup::Hit(value) => {
                if let Some(found) = from_value(&value) {
                    self.counters.hits.fetch_add(1, Ordering::Relaxed);
                    return Ok(Some(found));
                }
            }
            Lookup::Absent => {
                self.counters.absent_hits.fetch_add(1, Ordering::Relaxed);
                return Ok(None);
            }
            Lookup::Miss => {}
        }
        self.counters.misses.fetch_add(1, Ordering::Relaxed);
        self.counters
            .upstream_requests
            .fetch_add(1, Ordering::Relaxed);
        match ask(&self.upstream)? {
            Some((result, value)) => {
                self.store.put(key, value);
                Ok(Some(result))
            }
            None => {
                self.store.put_absent(key);
                Ok(None)
            }
        }
    }
}

impl<U: Upstream + 'static> ObjectReader for CachingReader<U> {
    fn changeset(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, ClientError> {
        self.read(
            Key::Changeset(repo.clone(), *id),
            |v| match v {
                Value::Changeset(c) => Some(c.as_ref().clone()),
                _ => None,
            },
            |up| {
                Ok(up
                    .changeset(repo, id)?
                    .map(|c| (c.clone(), Value::Changeset(Arc::new(c)))))
            },
        )
    }

    fn root_tree(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<TreeId>, ClientError> {
        self.read(
            Key::RootTree(repo.clone(), *changeset),
            |v| match v {
                Value::RootTree(t) => Some(*t),
                _ => None,
            },
            |up| {
                Ok(up
                    .root_tree(repo, changeset)?
                    .map(|t| (t, Value::RootTree(t))))
            },
        )
    }

    fn tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, ClientError> {
        self.read(
            Key::Tree(repo.clone(), *id),
            |v| match v {
                Value::Tree(t) => Some(t.as_ref().clone()),
                _ => None,
            },
            |up| {
                Ok(up
                    .tree(repo, id)?
                    .map(|t| (t.clone(), Value::Tree(Arc::new(t)))))
            },
        )
    }

    fn blob_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, ClientError> {
        self.read(
            Key::Blob(repo.clone(), *id),
            |v| match v {
                Value::Blob(b) => Some(b.as_ref().clone()),
                _ => None,
            },
            |up| {
                Ok(up.blob_frame(repo, id)?.map(|f| {
                    let value = Value::Blob(Arc::new(f.clone()));
                    (f, value)
                }))
            },
        )
    }
}
