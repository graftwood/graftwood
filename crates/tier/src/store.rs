//! What a tier remembers.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use graftwood_core::{BlobId, Changeset, ChangesetId, RepoId, Tree, TreeId};

/// What is asked for. Objects are immutable and named by content, so an entry
/// is right for as long as it exists; only absence can change.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Changeset(RepoId, ChangesetId),
    RootTree(RepoId, ChangesetId),
    Tree(RepoId, TreeId),
    Blob(RepoId, BlobId),
}

#[derive(Clone, Debug)]
pub enum Value {
    Changeset(Arc<Changeset>),
    RootTree(TreeId),
    Tree(Arc<Tree>),
    /// A blob's storage frame, which is what is sent as it is.
    Blob(Arc<Vec<u8>>),
}

impl Value {
    /// Roughly how much memory this holds, for the bound.
    pub fn size(&self) -> usize {
        match self {
            Self::Changeset(c) => {
                256 + c.changes().len() * 96 + c.message().len() + c.author().len()
            }
            Self::RootTree(_) => 32,
            Self::Tree(t) => 64 + t.len() * 96,
            Self::Blob(b) => b.len(),
        }
    }
}

/// What a lookup found.
#[derive(Clone, Debug)]
pub enum Lookup {
    Hit(Value),
    /// Recently asked for and not there. The tier above said so and it will
    /// be asked again after a short time, since an object can be uploaded.
    Absent,
    Miss,
}

/// A cache entry that is an object, or a note that there is none.
enum Slot {
    Object(Value),
    Absent(Instant),
}

struct Inner {
    map: HashMap<Key, (Slot, usize)>,
    bytes: usize,
}

/// A bounded in-memory store. (Task 6.4 gives it an eviction policy; until
/// then it admits objects only while there is room.)
pub struct MemoryStore {
    inner: Mutex<Inner>,
    max_bytes: usize,
    absent_ttl: Duration,
}

impl MemoryStore {
    pub fn new(max_bytes: usize, absent_ttl: Duration) -> Self {
        Self {
            inner: Mutex::new(Inner {
                map: HashMap::new(),
                bytes: 0,
            }),
            max_bytes,
            absent_ttl,
        }
    }

    pub fn get(&self, key: &Key) -> Lookup {
        let mut inner = self.inner.lock().unwrap();
        match inner.map.get(key) {
            None => Lookup::Miss,
            Some((Slot::Object(v), _)) => Lookup::Hit(v.clone()),
            Some((Slot::Absent(at), _)) if at.elapsed() < self.absent_ttl => Lookup::Absent,
            Some(_) => {
                if let Some((_, size)) = inner.map.remove(key) {
                    inner.bytes -= size;
                }
                Lookup::Miss
            }
        }
    }

    /// Remember an object. Returns whether it was kept.
    pub fn put(&self, key: Key, value: Value) -> bool {
        let size = value.size() + 64;
        if size > self.max_bytes / 4 {
            return false;
        }
        let mut inner = self.inner.lock().unwrap();
        if inner.bytes + size > self.max_bytes && !inner.map.contains_key(&key) {
            return false;
        }
        if let Some((_, old)) = inner.map.insert(key, (Slot::Object(value), size)) {
            inner.bytes -= old;
        }
        inner.bytes += size;
        true
    }

    /// Remember that the tier above has no such object.
    pub fn put_absent(&self, key: Key) {
        let mut inner = self.inner.lock().unwrap();
        if inner.bytes + 64 > self.max_bytes {
            return;
        }
        if let Some((_, old)) = inner.map.insert(key, (Slot::Absent(Instant::now()), 64)) {
            inner.bytes -= old;
        }
        inner.bytes += 64;
    }

    pub fn bytes(&self) -> usize {
        self.inner.lock().unwrap().bytes
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
