//! Storage traits and implementations.
//!
//! Scion keeps the changeset log, refs and derived data in a distributed
//! database and file content in cloud blob storage. graftwood does the same
//! behind small traits, so backends can be swapped (ADR 0012):
//!
//! | Trait | What it stores |
//! |---|---|
//! | [`BlobStore`] | file content, as storage frames, keyed by blob ID |
//! | [`ChangesetLog`] | the append-only log of changesets |
//! | [`AncestryIndex`] | parents and generation numbers, for fast graph queries |
//! | [`RefStore`] | refs, with compare-and-swap and an update log |
//! | [`DerivedStore`] | derived data, keyed by kind, version and changeset |
//! | [`TreeStore`] | tree objects, keyed by tree ID |
//! | [`PlacementStore`] | the paths each tree and blob has been put at, for access control |
//! | [`GitCommitMap`] | which git commit became which changeset, and back |
//!
//! [`MetaStore`] is everything except blob content, which SQLite and the
//! in-memory store provide together.
//!
//! Every operation is scoped to a [`RepoId`](graftwood_core::RepoId), so one
//! store serves many repositories (ADR 0004). All traits are synchronous and
//! `Send + Sync`: a server calls them from worker threads, and backends that
//! talk to the network block on it.
//!
//! The [`conformance`] module is a suite that every implementation must pass.

pub mod blob;
pub mod conformance;
pub mod derived;
pub mod error;
pub mod filesystem;
pub mod gitmap;
pub mod log;
pub mod memory;
pub mod placements;
pub mod reclaim;
pub mod refs;
pub mod s3;
pub mod shared;
pub mod sqlite;
pub mod trees;

pub use blob::{BlobEntry, BlobStore};
pub use derived::{DerivedStore, MAX_DERIVED_KIND_LEN, validate_derived_kind};
pub use error::StoreError;
pub use filesystem::{FsBlobStore, SyncStats};
pub use gitmap::{GitCommitMap, GitOid, GitOidError};
pub use log::{AncestryIndex, Appended, ChangesetLog, LogEntry};
pub use memory::MemoryStore;
pub use placements::{ObjectKind, Placement, PlacementStore};
pub use reclaim::{Reclaim, unix_now};
pub use refs::{CasOutcome, RefStore, RefUpdate};
pub use s3::{S3BlobStore, S3Config};
pub use shared::MetaStore;
pub use sqlite::SqliteStore;
pub use trees::TreeStore;
