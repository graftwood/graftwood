# WP4a specification: the engine's kernel modules

Behavior and interface for the modules below, so they can be written without reference to any earlier implementation. Names,
signatures, derive lists, the byte formats, the strings listed as **literal**, and the error variants are required exactly,
because other crates, stored data, and programs on the wire depend on them. Everything else (structure, helper names, comments,
documentation text, test text) is the implementer's own.

Crate: `graftwood-core`. It depends on `graftwood-proto` (the vocabulary types: `ObjectId`, `ObjectKind`, `EntryKind`,
`TreeEntry`, `RepoPath`, `Change`, `PathError`, and the rest), `thiserror`, and `blake3`. No `unsafe`, no I/O in these
modules, the workspace lint set, every public item documented, `cargo doc` clean.

## Files to write

`Cargo.toml`, `src/lib.rs`, `examples/basic.rs`, and the modules `hash`, `clock`, `error`, `encoding` (files `mod.rs`,
`tree.rs`, `frame.rs`, and `test.rs`), and `repo/derive.rs`. Each module `NAME` is a directory with `mod.rs`
and `test.rs` (module-local unit tests, behavioral names) unless noted. The rest of the crate exists and calls these
modules; do not edit it. `encoding/changeset.rs` also exists: `encoding/mod.rs` must declare it and re-export
`decode_changeset` and `encode_changeset` from it.

## `hash`: `object_id`

`pub fn object_id(kind: ObjectKind, payload: &[u8]) -> ObjectId` (`#[must_use]`, re-exported at the crate root). The id is the
BLAKE3 hash (32 bytes) of: the kind's name (`ObjectKind::name()`), one space byte (0x20), the payload's length written in decimal
ASCII (no padding, no sign), one NUL byte (0x00), then the payload. Example input for a blob of `hello\n`: the bytes of
`blob 6`, then 0x00, then `hello\n`. The same bytes under a different kind give a different id.

## `clock`: `Clock`, `SystemClock`, `FixedClock`

- `pub trait Clock: Send + Sync + std::fmt::Debug { fn now_millis(&self) -> u64; }`: milliseconds since the Unix epoch.
- `SystemClock`: a unit struct, `Debug, Clone, Copy, Default`, implements `Clock` from the operating system's time. A time
  before the epoch reads as 0, and a value too large for `u64` reads as `u64::MAX`.
- `FixedClock(pub u64)`: `Debug, Clone, Copy, PartialEq, Eq`, implements `Clock` and always returns its field.
- All three are re-exported at the crate root.

## `encoding`: trees and frames

### Tree encoding

`pub fn encode_tree(entries: &[TreeEntry]) -> Vec<u8>` (`#[must_use]`) and `pub fn decode_tree(bytes: &[u8]) -> Result<Vec<TreeEntry>>`.

An encoded tree is the concatenation of its entries in the given order; each entry is: one **kind byte**, the entry's name bytes,
one NUL byte, and the entry's 32 id bytes. Kind bytes: `f` (`EntryKind::File`), `x` (`Executable`), `l` (`Symlink`), `d`
(`Tree`). An empty entry list encodes to no bytes. Encoding does not sort or validate: callers pass entries already sorted by
name with valid unique names.

Decoding reads entries until the bytes are exhausted and validates each, in this order, failing with
`Error::Malformed { what: "tree", reason }` and these literal reasons:

1. the kind byte is not one of the four: `unknown entry kind`;
2. no NUL follows before the end: `unterminated name`;
3. the name bytes are not UTF-8: `name is not UTF-8`;
4. the name contains `/`, or is not a valid single path component (`RepoPath::new` rejects it: empty, `.`, `..`, containing NUL,
   over 255 bytes): `invalid entry name`;
5. the name is not strictly greater, by plain string order, than the previous entry's: `entries out of order` (so a repeated name
   is out of order too);
6. fewer than 32 bytes follow the NUL: `truncated id`.

An empty input decodes to an empty list.

**Crate-visible helpers.** `tree.rs` also defines, as `pub(crate)`, `kind_byte(EntryKind) -> u8` and
`kind_from_byte(u8) -> Result<EntryKind>` (the latter fails with the `unknown entry kind` error above). The existing file
`encoding/changeset.rs` imports them as `super::tree::{kind_byte, kind_from_byte}`, so `tree` must be a module of `encoding`
declared with `mod tree;` (not re-exported).

### Frame stream

A frame stream carries objects in bulk. Each frame is: the object's 32 id bytes, the length of its bytes as a **big-endian
`u64`**, then the bytes. Frames follow one another with nothing between.

- `FrameWriter`: `Debug, Default`. `new()` (`#[must_use]`) starts empty. `push(&mut self, id: ObjectId, bytes: &[u8])` appends one
  frame. `len(&self) -> usize` is the number of bytes written so far, `is_empty(&self) -> bool` is `len() == 0`,
  `finish(self) -> Vec<u8>` returns the stream (all `#[must_use]`). Pushing an empty `bytes` writes a frame with length 0.
- `pub fn decode_frames(bytes: &[u8]) -> Result<Vec<(ObjectId, &[u8])>>`: splits a stream into `(id, body)` pairs borrowing from
  `bytes`, in order. The ids are returned as written; verifying them is the caller's job. Empty input gives an empty list. A bad
  stream fails with `Error::Malformed { what: "frame", reason }` and these literal reasons, checked in this order for each
  frame: fewer than 32 bytes left: `truncated id`; fewer than 8 bytes left after the id: `truncated length`; a length that does
  not fit in `usize`: `length out of range`; fewer bytes left than the length says: `truncated body`.
- Both are re-exported at the crate root.

### `encoding/mod.rs`

Declares the modules `changeset`, `frame`, and `tree` (private), and re-exports `decode_changeset`, `encode_changeset`,
`FrameWriter`, `decode_frames`, `decode_tree`, `encode_tree` as public. Its module documentation summarizes the three
formats (trees, changesets in format version 1 with big-endian integers and length-prefixed strings, frames) in the writer's own words.

## `error`: `Error`, `Result`

`pub type Result<T> = std::result::Result<T, Error>;`

`pub enum Error`: `#[derive(Debug, thiserror::Error, PartialEq, Eq)]`, `#[non_exhaustive]`, re-exported with `Result` at the crate
root. Each variant is documented. Messages are lowercase with no trailing punctuation. Variants, fields, display texts (**literal**,
with `{...}` standing for the field, `{x:?}` for its `Debug` form), and code:

| Variant | Fields | Display | `code()` |
| --- | --- | --- | --- |
| `InvalidPath(PathError)` | `#[from]` | the inner error's display, transparently | `InvalidPath` |
| `InvalidChange` | `path: String`, `rule: &'static str` | `invalid change at {path:?}: {rule}` | `InvalidChange` |
| `NotFound(ObjectId)` | | `object {0} not found` | `NotFound` |
| `NoSuchRef(String)` | | `ref {0:?} not found` | `NotFound` |
| `RefConflict` | `name: String`, `current: Option<ObjectId>` | `ref {name:?} conflict: it points at {X}` where X is the id, or `nothing` when `current` is `None` | `RefConflict` |
| `CorruptObject` | `expected: ObjectId`, `actual: ObjectId` | `object {expected} hashes to {actual}` | `CorruptObject` |
| `Malformed` | `what: &'static str`, `reason: &'static str` | `malformed {what}: {reason}` | `Malformed` |
| `NoSuchPath` | `changeset: ObjectId`, `path: RepoPath` | `path {path:?} not found in changeset {changeset}` where `{path:?}` is the `Debug` of the path's text (`path.as_str()`) | `NotFound` |
| `LimitExceeded` | `limit: u64` | `limit exceeded: at most {limit}` | `LimitExceeded` |
| `InChain` | `index: usize`, `source: Box<Error>` | `changeset {index} of the chain: {source}` | the **inner** error's code |
| `InvalidArgument` | `reason: String` | `invalid argument: {reason}` | `InvalidArgument` |
| `NotOnFirstParentLine` | `until: ObjectId` | `{until} is not on the first-parent line being walked` | `NotOnFirstParentLine` |
| `Storage` | `operation: &'static str`, `message: String` | `storage failed during {operation}: {message}` | `StorageError` |
| `CorruptStore` | `reason: String` | `corrupt store: {reason}` | `CorruptStore` |
| `MergeConflict` | `paths: Vec<RepoPath>` | `{n} path conflicts: {list}` when exactly one path, otherwise `{n} paths conflict: {list}`, where `{list}` is the paths' text joined by `, ` | `MergeConflict` |

`pub fn code(&self) -> &'static str` (`#[must_use]`) returns the code column: the stable name a server puts on the wire. Add no
variants. Every variant's documentation says when it occurs, as the table's wording does (in the writer's own words).

## `repo/derive.rs`: root-tree derivation

Crate-visible (`pub(super)`) items, used by `repo/mod.rs`:

- `struct Derived { root: ObjectId, trees: Vec<(ObjectId, Vec<u8>)> }` (`Debug`; both fields `pub(super)`): the new root tree's id and
  every tree that had to be made, as `(id, canonical payload)`, in the order described below.
- `fn derive_root_tree(objects: &dyn ObjectStore, base: Option<ObjectId>, changes: &[Change]) -> Result<Derived>` where
  `ObjectStore` is `crate::store::ObjectStore` (its `get(&self, ObjectId) -> Result<Arc<[u8]>>` reads an object's bytes). It reads
  only; it stores nothing.

**What it computes.** `base` is the id of the root tree to start from, or `None` for the empty tree. The result is that tree with
`changes` applied. Only the directories on the path from each changed file up to the root are read and rewritten; every other
entry keeps its kind and id without being read, so the cost follows the number of changes and their depth, never the repository's
size. Reading a directory is `objects.get(id)` then `decode_tree`; errors from either propagate.

**Applying changes.** Every `Delete` is applied first, in the order given, then every `Upsert` in the order given (callers pass
changes sorted by path). Deletes first lets one changeset replace a file by a directory of the same name or the reverse.

- **Delete of `p`:** walks down the components. The final component must name an existing non-directory entry (`File`, `Executable`,
  or `Symlink`) of its directory, and it is removed. A directory left with no entries by a delete is removed from its parent too, all
  the way up (a root left empty stays, as the empty tree).
- **Upsert of `p` with `(kind, blob)`:** creates missing intermediate directories. At the final component: an absent entry is added; an
  existing non-directory entry is **replaced** unless it already has exactly that kind and blob; an existing directory is an error.
  An intermediate component that is an existing non-directory entry is an error.

Errors are `Error::InvalidChange { path, rule }` with `path` the full path of the change as text and these literal rules:
`deletes a directory` (the final component of a delete is a directory), `deletes a missing file` (the final component is absent, or an
intermediate component is absent or is not a directory), `upsert does not change the file` (identical kind and blob already there),
`path is a directory` (the final component of an upsert is a directory), `a parent is a file` (an intermediate component of an upsert
is a non-directory entry), and `empty path` (a path with no components; cannot occur with a valid `RepoPath`, but the check exists).

**Writing the result.** Every directory that was loaded or created, and that ends non-empty, is encoded with `encode_tree` (entries in
ascending name order) and its id is `object_id(ObjectKind::Tree, payload)`. A rewritten child directory's id goes into its parent's
entry with kind `EntryKind::Tree`. `trees` lists each such directory once, **children before their parent, and siblings in ascending
name order** (a depth-first walk in name order that appends after visiting children), so the root is last. A directory that ends empty is
dropped, with its entry. If the whole result is empty, `root` is the id of the empty tree (the empty payload under kind `tree`) and
`trees` holds exactly that one empty-payload tree. A directory entry that was never loaded keeps its original id and is not listed
in `trees`.

## `lib.rs`

Crate documentation (the writer's own words): what the engine is (a server-centric, content-addressed source-control engine for
monorepos whose clients are mostly always-online agents and jobs, usable in-process with no transport), what it holds (a list
naming the public pieces: `object_id`, the encodings and frames, the storage ports `ObjectStore` and `MetadataStore` and their memory
implementations, `Repository`, the time port), what it deliberately does not hold (durable storage is in `graftwood-store`, so no
native code here; no transport, which is `graftwood-server`'s job), how it relates to `graftwood-proto` (every protocol item is
re-exported so the types are the same types), and a short runnable example that creates two changesets (add a file, then delete it),
moves `main`, and checks the final tree is empty. The documentation links the items it names and has no broken links.

Module declarations, exactly (private unless stated): `blame`, `clock`, `derived`, `encoding`, `error`, `hash`, `query`, `rebase`,
`repo`, `store`, `pub mod testing` (only with `#[cfg(any(test, feature = "testing"))]`), `textmerge`.

Re-exports, exactly these names and no others: from `clock`: `Clock`, `FixedClock`, `SystemClock`; from `encoding`: `FrameWriter`,
`decode_changeset`, `decode_frames`, `decode_tree`, `encode_changeset`, `encode_tree`; from `error`: `Error`, `Result`; from `hash`:
`object_id`; from `rebase`: `RebasePlan`, `land`; from `repo`: `MAX_CHAIN`, `MAX_CHANGES`, `MAX_FETCH_BYTES`, `MAX_FETCH_OBJECTS`,
`MAX_TEXT`, `Repository`; from `store`: `LogRecord`, `MemoryMetadataStore`, `MemoryObjectStore`, `MetadataStore`, `NewObject`,
`ObjectStore`, `Replayed`, `check_batch`. And from `graftwood_proto`: the crate itself (`pub use graftwood_proto;`) and these
items: `BlameResponse`, `BlameRun`, `ChainCreated`, `ChainItem`, `Change`, `ChangesRequest`, `ChangesResponse`, `Changeset`,
`ChangesetInfo`, `ChangesetRecord`, `ChangesetSummary`, `CreateChain`, `CreateChangeset`, `DaemonInfo`, `DiffPage`, `DiffRequest`,
`EntryKind`, `ErrorBody`, `FetchObjects`, `IsAncestorRequest`, `IsAncestorResponse`, `LandRequest`, `LandResponse`, `ListRefs`,
`ListTreeRequest`, `ListedEntry`, `LogPage`, `LogRequest`, `MergeBaseRequest`, `MergeBaseResponse`, `ObjectId`, `ObjectKind`,
`PROTOCOL_VERSION`, `ParseIdError`, `PathError`, `PrincipalInfo`, `ReadFileRequest`, `RebaseRequest`, `RebaseResponse`, `RefPage`,
`RefValue`, `RepoPath`, `Rescan`, `RevertRequest`, `ServerInfo`, `StatEntry`, `StatRequest`, `StoredObjects`, `Token`, `TreeEntry`,
`TreePage`, `UpdateRef`, `WatchRequest`, `WatchResponse`, `WhoAmI`, and the modules `daemon`, `server`, `version`, plus the functions
`is_compatible`. Check by building the workspace: every crate that uses `graftwood_core::...` must still compile.

## `examples/basic.rs`

A program with `fn main() -> graftwood_core::Result<()>` that, with an in-memory `Repository`: stores two blobs; creates a first changeset
adding `README.md` and `src/main.rs`; points `main` at it; stores a new version of `src/main.rs`; creates a second changeset on the first;
moves `main` to it with the first as the expected value; prints one line `main -> {target} (version {version})`; prints one line per
entry of the second changeset's root tree as `{kind:?} {id} {name}`; then tries the same move again (which now conflicts) and prints
`expected failure: {error}`. It exits successfully. It has a module comment saying what it shows and how to run it
(`cargo run -p graftwood-core --example basic`).

## `Cargo.toml`

Package fields inherited from the workspace (`version`, `edition`, `rust-version`, `license`, `repository`, each `.workspace = true`),
`name = "graftwood-core"`, a `description`, `documentation = "https://docs.rs/graftwood"`, `readme = "../../README.md"`, `keywords`
(at most five, including `vcs`, `source-control`, `monorepo`), `categories = ["development-tools"]`. Dependencies, each from the
workspace with a one-line comment saying why: `graftwood-proto` (the protocol, re-exported so the types are the same), `thiserror`
(the error type), `blake3` (object ids). Feature `testing = []` (default off), commented: conformance suites for the storage ports
for the tests of any store implementation. A `[[test]]` entry `name = "simulation"` with `required-features = ["testing"]` (the
seeded concurrency runs). `[lints] workspace = true`.

## Acceptance

- `crates/graftwood-core/tests/wp4a_contract.rs` (given) passes.
- Per-module unit tests in `test.rs`, covering the failure paths of each rule above; every file at least 90% line coverage.
- The whole crate's existing tests still pass, with `--all-features`.
- `cargo fmt`, `cargo clippy --all-targets --all-features -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps` clean.
- `cargo run -p graftwood-core --example basic` exits 0 and prints the lines described.
