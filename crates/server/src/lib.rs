//! The authoritative tier: creates changesets, answers object queries, moves
//! refs and merges (ADR 0012 describes the storage it builds on).
//!
//! A [`Server`] is a plain value over two stores, one for blob content and
//! one for everything else, so it runs in a test against memory, or against
//! SQLite and the filesystem or S3. It does no networking: transports call
//! into it.

pub mod access;
pub mod backfill;
pub mod backup;
pub mod blame;
pub mod blobs;
pub mod changesets;
pub mod copies;
pub mod create;
pub mod derive;
pub mod diff;
pub mod dispatch;
pub mod error;
pub mod fsck;
pub mod gate;
pub mod gc;
pub mod graph;
pub mod history;
pub mod idempotency;
pub mod land;
pub mod limits;
pub mod merge;
pub mod merge_op;
pub mod path_history;
pub mod placement;
pub mod process;
pub mod rebase;
pub mod refs;
pub mod revert;
pub mod search;
pub mod service;
pub mod signal;
pub mod skiplist;
pub mod tree_ops;
pub mod unlanded;
pub mod webhook;

#[cfg(test)]
mod net_tests;
#[cfg(test)]
mod simulation;
#[cfg(test)]
pub(crate) mod testutil;

use std::sync::Arc;

use graftwood_store::{BlobStore, MemoryStore, MetaStore};

pub use graftwood_core::linediff;
/// The transport, shared with the other tiers (`graftwood-net`).
pub use graftwood_net as net;

pub use create::{CreatedChangeset, NewChangeset};
pub use diff::{DiffEntry, MergeBaseDiff};
pub use error::ServerError;
pub use history::{HistoryCursor, HistoryEntry, HistoryMode, HistoryPage};
pub use land::LandOutcome;
pub use limits::Limits;
pub use merge::{Conflict, ConflictKind, MergeEntry, TreeMerge};
pub use merge_op::{MergeOutcome, MergeRequest};
pub use rebase::{RebaseOutcome, StackRebase};
pub use refs::{MoveMode, RefMove, is_allowed_ref_name};
pub use revert::{RevertOutcome, RevertRequest};
pub use tree_ops::{ChangeError, FileEntry};
pub use unlanded::UnlandedPage;

/// The server logic over a blob store `B` and a metadata store `M`.
pub struct Server<B, M> {
    blobs: B,
    meta: M,
    limits: Limits,
    ref_signal: signal::RefSignal,
    /// Derived-data types computed as soon as a changeset is created.
    eager: Vec<derive::EagerHook<B, M>>,
    /// Asked before a ref moves.
    gate: Option<Arc<dyn gate::RefGate>>,
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    pub fn new(blobs: B, meta: M) -> Self {
        Self {
            blobs,
            meta,
            limits: Limits::default(),
            ref_signal: signal::RefSignal::default(),
            eager: Vec::new(),
            gate: None,
        }
    }

    /// Ask `gate` before any ref moves or is deleted (ADR 0051).
    pub fn with_ref_gate(mut self, gate: Arc<dyn gate::RefGate>) -> Self {
        self.gate = Some(gate);
        self
    }

    /// Replace the request limits. Values the format forbids are lowered to
    /// what it allows.
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits.clamped();
        self
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    pub fn blobs(&self) -> &B {
        &self.blobs
    }

    pub fn meta(&self) -> &M {
        &self.meta
    }
}

/// A server over a single in-memory store, for tests and examples.
pub type InMemoryServer = Server<Arc<MemoryStore>, Arc<MemoryStore>>;

impl InMemoryServer {
    pub fn in_memory() -> Self {
        let store = Arc::new(MemoryStore::new());
        Server::new(Arc::clone(&store), store)
    }
}

impl<B, M> Server<B, M> {
    pub(crate) fn ref_signal(&self) -> &signal::RefSignal {
        &self.ref_signal
    }
}
