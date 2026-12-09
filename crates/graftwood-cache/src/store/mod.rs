//! The cache's memory: two generations of objects, evicted by generation.
//!
//! New objects go in the young generation. A hit in the old one is copied into the young
//! one, and when the young passes half the bound it becomes the old one and the old one
//! is dropped. There is no per-object bookkeeping, and a restart empties it, which costs
//! refetching and never correctness, because everything in it is immutable and was
//! checked against its id on the way in.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};

use graftwood_core::{MemoryObjectStore, NewObject, ObjectId, ObjectKind, ObjectStore, Result};

/// An in-memory object store of two generations, bounded by `max_bytes`.
pub struct Generations {
    max_bytes: u64,
    state: Mutex<State>,
}

struct State {
    young: MemoryObjectStore,
    old: MemoryObjectStore,
}

impl Generations {
    /// A store that holds about `max_bytes`: at most that much and a batch or two more.
    #[must_use]
    pub fn new(max_bytes: u64) -> Self {
        Self {
            max_bytes,
            state: Mutex::new(State {
                young: MemoryObjectStore::new(),
                old: MemoryObjectStore::new(),
            }),
        }
    }

    /// How many bytes the two generations hold together.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        let state = self.lock();
        state.young.total_bytes() + state.old.total_bytes()
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn rotate_if_full(&self, state: &mut State) {
        if state.young.total_bytes() > self.max_bytes / 2 {
            state.old = std::mem::replace(&mut state.young, MemoryObjectStore::new());
        }
    }
}

impl fmt::Debug for Generations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Generations")
            .field("max_bytes", &self.max_bytes)
            .field("bytes", &self.bytes())
            .finish_non_exhaustive()
    }
}

impl ObjectStore for Generations {
    fn put_all(&self, objects: &[NewObject<'_>]) -> Result<()> {
        let mut state = self.lock();
        state.young.put_all(objects)?;
        self.rotate_if_full(&mut state);
        Ok(())
    }

    fn get(&self, id: ObjectId) -> Result<Arc<[u8]>> {
        let mut state = self.lock();
        if let Ok(found) = state.young.get(id) {
            return Ok(found);
        }
        let found = state.old.get(id)?;
        // A hit in the old generation is copied into the young one, so what is used
        // survives the next rotation. The kind is not stored, so it is found by hashing.
        if let Some(kind) = [ObjectKind::Blob, ObjectKind::Tree]
            .into_iter()
            .find(|kind| graftwood_core::object_id(*kind, &found) == id)
        {
            state.young.put_all(&[NewObject::new(id, kind, &found)])?;
            self.rotate_if_full(&mut state);
        }
        Ok(found)
    }

    fn contains(&self, id: ObjectId) -> Result<bool> {
        let state = self.lock();
        Ok(state.young.contains(id) || state.old.contains(id))
    }
}

#[cfg(test)]
mod test;
