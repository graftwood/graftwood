//! The Graftwood engine: a content-addressed source-control core for
//! monorepos whose clients are mostly always-online agents and jobs.
//!
//! The engine runs in-process and needs no transport. A [`Repository`] keeps
//! blobs, trees, and changesets by id, records history as an append-only log,
//! and moves named refs with compare-and-swap.
//!
//! # What is here
//!
//! - [`object_id`], which names an object by hashing its kind and bytes.
//! - The byte formats: [`encode_tree`] and [`decode_tree`], [`encode_changeset`]
//!   and [`decode_changeset`], and frame streams ([`FrameWriter`],
//!   [`decode_frames`]).
//! - The storage ports [`ObjectStore`] and [`MetadataStore`], with the
//!   in-memory [`MemoryObjectStore`] and [`MemoryMetadataStore`].
//! - [`Repository`], which creates changesets, derives their trees, answers
//!   history queries, and rebases and lands work.
//! - The time port: [`Clock`], [`SystemClock`], and [`FixedClock`].
//!
//! # What is not here
//!
//! Durable storage lives in `graftwood-store`, which is why this crate holds
//! no native code. Serving the engine over a network is the job of
//! `graftwood-server`, so there is no transport here either.
//!
//! # Relation to `graftwood-proto`
//!
//! Every item of [`graftwood_proto`] is re-exported from this crate rather
//! than mirrored, so `graftwood_core::ObjectId` and
//! `graftwood_proto::ObjectId` are the same type.
//!
//! # Example
//!
//! Add two files, change one of them in a second changeset, move `main`, and
//! read the listing back:
//!
//! ```
//! use graftwood_core::{
//!     Change, CreateChangeset, EntryKind, RepoPath, Repository, UpdateRef,
//! };
//!
//! # fn main() -> graftwood_core::Result<()> {
//! let mut repo = Repository::new();
//! let write = |repo: &mut Repository, at: &str, text: &str| -> graftwood_core::Result<Change> {
//!     Ok(Change::Upsert {
//!         path: RepoPath::new(at)?,
//!         kind: EntryKind::File,
//!         blob: repo.put_blob(text.as_bytes())?,
//!     })
//! };
//!
//! let setup = vec![write(&mut repo, "a.txt", "alpha")?, write(&mut repo, "b.txt", "beta")?];
//! let v1 = repo.create_changeset(CreateChangeset::new(vec![], setup, "ci", "seed"))?;
//!
//! let edit = vec![write(&mut repo, "b.txt", "beta, revised")?];
//! let v2 = repo.create_changeset(CreateChangeset::new(vec![v1.id], edit, "ci", "revise b"))?;
//!
//! let head = repo.update_ref("main", UpdateRef::new(None, v2.id))?;
//! assert_eq!(head.target, v2.id);
//!
//! let listing = repo.tree(v2.root_tree)?;
//! let names: Vec<&str> = listing.iter().map(|e| e.name.as_str()).collect();
//! assert_eq!(names, ["a.txt", "b.txt"]);
//! assert_eq!(listing[0].id, repo.tree(v1.root_tree)?[0].id);
//! assert_ne!(listing[1].id, repo.tree(v1.root_tree)?[1].id);
//! # Ok(())
//! # }
//! ```

mod blame;
mod clock;
mod derived;
mod encoding;
mod error;
mod hash;
mod query;
mod rebase;
mod repo;
mod store;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod textmerge;

pub use clock::{Clock, FixedClock, SystemClock};
pub use encoding::{
    FrameWriter, decode_changeset, decode_frames, decode_tree, encode_changeset, encode_tree,
};
pub use error::{Error, Result};
pub use graftwood_proto;
pub use graftwood_proto::{
    BlameResponse, BlameRun, ChainCreated, ChainItem, Change, ChangesRequest, ChangesResponse,
    Changeset, ChangesetInfo, ChangesetRecord, ChangesetSummary, CreateChain, CreateChangeset,
    DaemonInfo, DiffPage, DiffRequest, EntryKind, ErrorBody, FetchObjects, IsAncestorRequest,
    IsAncestorResponse, LandRequest, LandResponse, ListRefs, ListTreeRequest, ListedEntry, LogPage,
    LogRequest, MergeBaseRequest, MergeBaseResponse, ObjectId, ObjectKind, PROTOCOL_VERSION,
    ParseIdError, PathError, PrincipalInfo, ReadFileRequest, RebaseRequest, RebaseResponse,
    RefPage, RefValue, RepoPath, Rescan, RevertRequest, ServerInfo, StatEntry, StatRequest,
    StoredObjects, Token, TreeEntry, TreePage, UpdateRef, WatchRequest, WatchResponse, WhoAmI,
    daemon, is_compatible, server, version,
};
pub use hash::object_id;
pub use rebase::{RebasePlan, land};
pub use repo::{MAX_CHAIN, MAX_CHANGES, MAX_FETCH_BYTES, MAX_FETCH_OBJECTS, MAX_TEXT, Repository};
pub use store::{
    LogRecord, MemoryMetadataStore, MemoryObjectStore, MetadataStore, NewObject, ObjectStore,
    Replayed, check_batch,
};
