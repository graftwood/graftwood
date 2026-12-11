//! The wire vocabulary of Graftwood.
//!
//! Every value that crosses a process boundary between a Graftwood client and
//! server is a type from this crate, and each type fixes the JSON form it has
//! on the wire. That covers object ids, repository paths, tree entries,
//! changesets and their requests, refs, error bodies, and the request and
//! response payloads of the history, diff, blame, snapshot, rebase, access,
//! and daemon APIs.
//!
//! The crate also holds [`PROTOCOL_VERSION`] and [`is_compatible`], the rule a
//! client applies to decide whether it can bind to a server.
//!
//! # What is not here
//!
//! There is no transport, no async runtime, no I/O, and no behavior beyond
//! validating and converting the values the crate defines. Code that hashes,
//! stores, or answers requests belongs to the engine. The split is deliberate:
//! a client that only makes calls can link this crate alone, without dragging
//! in a server's dependencies.
//!
//! # Example
//!
//! ```
//! use graftwood_proto::{Change, CreateChangeset, EntryKind, ObjectId, RepoPath};
//!
//! let blob = ObjectId::from_bytes([7; 32]);
//! let change = Change::Upsert {
//!     path: RepoPath::new("src/main.rs")?,
//!     kind: EntryKind::File,
//!     blob,
//! };
//! let request = CreateChangeset::new(vec![], vec![change], "agent", "add main");
//!
//! let text = serde_json::to_string(&request)?;
//! let decoded: CreateChangeset = serde_json::from_str(&text)?;
//! assert_eq!(decoded, request);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

pub mod access;
pub mod blame;
pub mod changeset;
pub mod daemon;
pub mod diff;
pub mod failure;
pub mod history;
pub mod object;
pub mod path;
pub mod rebase;
pub mod refs;
pub mod server;
pub mod snapshot;
pub mod transfer;
pub mod tree;
pub mod version;

pub use access::{PrincipalInfo, WhoAmI};
pub use blame::{BlameResponse, BlameRun};
pub use changeset::{
    ChainCreated, ChainItem, Change, Changeset, ChangesetInfo, ChangesetRecord, CreateChain,
    CreateChangeset,
};
pub use daemon::{
    ChangesRequest, ChangesResponse, DaemonInfo, Rescan, Token, WatchRequest, WatchResponse,
};
pub use diff::{DiffPage, DiffRequest};
pub use failure::ErrorBody;
pub use history::{
    ChangesetSummary, IsAncestorRequest, IsAncestorResponse, LogPage, LogRequest, MergeBaseRequest,
    MergeBaseResponse,
};
pub use object::{ObjectId, ObjectKind, ParseIdError};
pub use path::{PathError, RepoPath};
pub use rebase::{LandRequest, LandResponse, RebaseRequest, RebaseResponse, RevertRequest};
pub use refs::{ListRefs, RefPage, RefValue, UpdateRef};
pub use server::ServerInfo;
pub use snapshot::{
    ListTreeRequest, ListedEntry, ReadFileRequest, StatEntry, StatRequest, TreePage,
};
pub use transfer::{FetchObjects, StoredObjects};
pub use tree::{EntryKind, TreeEntry};
pub use version::{PROTOCOL_VERSION, is_compatible};
