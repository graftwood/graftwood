//! A wake-up for callers waiting on ref changes.
//!
//! Moves made through this server notify it directly, so a waiter in the same
//! process wakes at once. Moves made by another process or server instance
//! sharing the same store cannot notify us, so waiters also re-check the store
//! on a short timer.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

/// A counter of ref moves with a way to wait for it to change.
#[derive(Default)]
pub struct RefSignal {
    moves: Mutex<u64>,
    changed: Condvar,
}

impl RefSignal {
    /// Record that a ref moved and wake every waiter.
    pub fn notify(&self) {
        let mut moves = self.moves.lock().expect("ref signal lock poisoned");
        *moves += 1;
        self.changed.notify_all();
    }

    /// The current count. Read this before looking at the store, then pass it
    /// to [`wait_changed`](Self::wait_changed), so a move that happens in
    /// between is not missed.
    pub fn current(&self) -> u64 {
        *self.moves.lock().expect("ref signal lock poisoned")
    }

    /// Block until the count differs from `seen`, or `timeout` passes.
    pub fn wait_changed(&self, seen: u64, timeout: Duration) {
        let guard = self.moves.lock().expect("ref signal lock poisoned");
        let _ = self
            .changed
            .wait_timeout_while(guard, timeout, |moves| *moves == seen)
            .expect("ref signal lock poisoned");
    }
}
