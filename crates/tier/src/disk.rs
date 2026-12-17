//! The daemon's store: trees and blobs on disk, the rest in memory (task 6.5,
//! ADR 0044).
//!
//! A node's disk holds the bulk of what its jobs read, and it survives a
//! restart. Changesets and root-tree answers are small, and notes of absence
//! are short-lived, so they stay in memory. The disk side is the client's
//! `DiskCache`: bounded, verified on every read, safe for several processes.

use std::io;
use std::path::Path;
use std::time::Duration;

use graftwood_client::cache::DiskCache;
use std::sync::Arc;

use crate::store::{Key, Lookup, MemoryStore, ObjectStore, Value};

pub struct DiskStore {
    disk: DiskCache,
    memory: MemoryStore,
}

impl DiskStore {
    /// Keep up to `disk_bytes` of trees and blobs in `dir`, and up to
    /// `memory_bytes` of everything else.
    pub fn open(
        dir: impl AsRef<Path>,
        disk_bytes: u64,
        memory_bytes: usize,
        absent_ttl: Duration,
    ) -> io::Result<Self> {
        Ok(Self {
            disk: DiskCache::open(dir.as_ref(), disk_bytes)?,
            memory: MemoryStore::new(memory_bytes, absent_ttl),
        })
    }

    pub fn disk(&self) -> &DiskCache {
        &self.disk
    }

    pub fn memory(&self) -> &MemoryStore {
        &self.memory
    }
}

impl ObjectStore for DiskStore {
    fn get(&self, key: &Key) -> Lookup {
        // Absence is a memory note whatever the object kind.
        match self.memory.get(key) {
            Lookup::Miss => {}
            other => return other,
        }
        match key {
            Key::Tree(_, id) => self
                .disk
                .get_tree(id)
                .map_or(Lookup::Miss, |t| Lookup::Hit(Value::Tree(Arc::new(t)))),
            Key::Blob(_, id) => self
                .disk
                .get_blob_frame(id)
                .map_or(Lookup::Miss, |f| Lookup::Hit(Value::Blob(Arc::new(f)))),
            Key::Changeset(..) | Key::RootTree(..) => Lookup::Miss,
        }
    }

    fn put(&self, key: Key, value: Value) -> bool {
        match (&key, &value) {
            (Key::Tree(..), Value::Tree(tree)) => self.disk.put_tree(tree).unwrap_or_else(|e| {
                tracing::warn!("cannot store a tree on disk: {e}");
                false
            }),
            (Key::Blob(_, id), Value::Blob(frame)) => {
                self.disk.put_blob_frame(id, frame).unwrap_or_else(|e| {
                    tracing::warn!("cannot store a blob on disk: {e}");
                    false
                })
            }
            _ => self.memory.put(key, value),
        }
    }

    fn put_absent(&self, key: Key) {
        self.memory.put_absent(key);
    }

    fn report(&self, out: &mut crate::metrics::Prom) {
        self.memory.report(out);
        let d = self.disk.stats();
        out.gauge("store_disk_bytes", "Bytes held on disk.", d.bytes);
        out.gauge(
            "store_disk_limit_bytes",
            "The disk bound.",
            self.disk.max_bytes(),
        );
        out.gauge("store_disk_entries", "Objects held on disk.", d.entries);
        out.counter(
            "store_disk_evictions_total",
            "Objects evicted from disk.",
            d.evictions,
        );
        out.counter(
            "store_disk_corrupt_total",
            "Damaged files found and removed.",
            d.corrupt,
        );
    }
}
