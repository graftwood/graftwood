# WP3 specification: the protocol crate's vocabulary types

This describes behavior and interface for the types below, so they can be written without reference to any earlier
implementation. Names, field names, derive lists, serde attributes, the strings listed as literal, and the JSON forms are
**required exactly**: other crates, other programs, and stored data depend on them. Everything else (code structure,
helper names, comments, documentation text, test text) is the implementer's own.

Crate: `graftwood-proto`. Its only runtime dependency is `serde` (with derive). `serde_json` is available to tests and
doc examples only. The crate has no transport, no runtime, no I/O, and uses no `unsafe`. Every public item has
documentation, and `cargo doc` must have no warnings. The workspace lint set applies (see `Cargo.toml`
`[workspace.lints]`); no blanket `#[allow]` outside test modules.

## What is in scope

The modules `object`, `path`, `tree`, `changeset`, `transfer`, `server`, `failure`, `refs`, and `version`, the crate root
`lib.rs` (the module list and the re-exports), the crate's `README.md`, and its `Cargo.toml`. The other modules of the
crate (`access`, `blame`, `daemon`, `diff`, `history`, `snapshot`, `rebase`) exist already, are not part of this work, and
are used as they are. Module layout: each module is a directory `NAME/` with `mod.rs` (a short module description, the
`mod types;` declaration, the public re-exports, and `#[cfg(test)] mod test;`), `types.rs` (the definitions, or for
`version` the code itself in `mod.rs`), and `test.rs` (unit tests).

## `object`: `ObjectId`, `ParseIdError`, `ObjectKind`

**`ObjectId`**: a 32-byte content hash. `Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord`. A hand-written `Debug`
prints `ObjectId(` followed by the 64-character text form and `)`.

- `pub const LEN: usize = 32`.
- `const fn from_bytes([u8; 32]) -> Self` and `const fn as_bytes(&self) -> &[u8; 32]`, both `#[must_use]`.
- **Text form** (`Display`, `FromStr`): exactly 64 characters, each a lowercase hex digit `0-9a-f`, two per byte, first
  byte first. `to_string()` of any id is its text form. Parsing accepts nothing else.
- **`FromStr` errors** (`type Err = ParseIdError`): a string whose length in **bytes** is not 64 is
  `ParseIdError::Length(n)` with that byte length, checked first; otherwise the first character, left to right, that is
  not `0-9a-f` (uppercase letters are not accepted) is `ParseIdError::Digit(c)` with that character.
- **JSON form**: a JSON string holding the text form. Deserializing parses it, and a bad string fails with a serde error
  whose message is the `ParseIdError`'s display text.

**`ParseIdError`**: `Debug, Clone, PartialEq, Eq`, `#[non_exhaustive]`, implements `std::error::Error`. Variants
`Length(usize)` and `Digit(char)`. Display texts, literally:
`object id must be 64 characters, got {len}` and `object id holds {digit:?}, not a lowercase hex digit` (`{digit:?}` is
the `Debug` form of the char, with quotes).

**`ObjectKind`**: `Debug, Clone, Copy, PartialEq, Eq, Hash`, and serde `Serialize, Deserialize` with
`rename_all = "snake_case"`. Variants `Blob`, `Tree`, `Changeset`. `const fn name(self) -> &'static str` (`#[must_use]`)
returns `"blob"`, `"tree"`, `"changeset"`; this is the word that begins the header of the hashed bytes, so it is part of
the id derivation. The JSON form of a kind is its snake-case name as a string.

## `path`: `RepoPath`, `PathError`

**`RepoPath`**: a validated, relative, `/`-separated path inside a repository. `Debug, Clone, PartialEq, Eq, Hash,
PartialOrd, Ord`. The order is plain string order of the text. It owns a `String`.

- `pub const MAX_COMPONENT: usize = 255` and `pub const MAX_LEN: usize = 4096`, in bytes.
- `new(impl Into<String>) -> Result<Self, PathError>` validates and wraps. `as_str(&self) -> &str`.
  `components(&self) -> impl Iterator<Item = &str>` yields the `/`-separated parts in order. `Display` prints the text.
- **Rules.** The whole path is first checked against `MAX_LEN` (a path longer than 4096 bytes is refused, before its
  components are looked at). Then the path is split on `/` and the **first** component, left to right, that breaks a
  rule decides the error. A component breaks, in this order: it is empty (this covers an empty path, a leading or trailing
  `/`, and `//`); it is exactly `.` or `..`; it contains a NUL (`\0`); it contains `/` (cannot occur after splitting, but the
  check exists on a crate-visible helper); it is longer than 255 bytes. The empty path `""` is invalid (one empty component).
  Names such as `.git` or `a.b` are valid.
- A crate-visible function `component_violation(&str) -> Option<&'static str>` applies the per-component rules and
  returns the rule text; other modules of this crate may call it.
- **JSON form**: a JSON string. Deserializing runs `new`, and a rule violation fails with a serde error whose message is
  the `PathError`'s display text.

**`PathError`**: `Debug, Clone, PartialEq, Eq`, `#[non_exhaustive]`, implements `std::error::Error`. Public fields
`path: String` (the rejected text) and `rule: &'static str`. Display: `invalid path {path:?}: {rule}`.

**Rule texts, literally** (they are matched by tests elsewhere): `empty component`, ``` `.` or `..` component ```
(with the backticks), `component contains NUL`, ``` component contains `/` ``` (with the backticks),
`component longer than 255 bytes`, `path longer than 4096 bytes`.

## `tree`: `EntryKind`, `TreeEntry`

**`EntryKind`**: `Debug, Clone, Copy, PartialEq, Eq, Hash`, serde with `rename_all = "snake_case"`. Variants `File`,
`Executable`, `Symlink`, `Tree` (JSON `"file"`, `"executable"`, `"symlink"`, `"tree"`). For the first three the entry's
id names a blob (for a symlink, a blob holding the target); for `Tree` it names a tree.

**`TreeEntry`**: `Debug, Clone, PartialEq, Eq`, serde, `#[non_exhaustive]`. Public fields `name: String` (one path
component, unique in its tree), `kind: EntryKind`, `id: ObjectId`. `new(impl Into<String>, EntryKind, ObjectId)`
(`#[must_use]`). JSON: `{"name": ..., "kind": ..., "id": ...}`.

## `changeset`: `Change`, `CreateChangeset`, `Changeset`, `ChangesetInfo`, `ChangesetRecord`, `ChainItem`, `CreateChain`, `ChainCreated`

**`Change`**: `Debug, Clone, PartialEq, Eq`, serde, an **internally tagged** enum: tag field `op`, `rename_all =
"snake_case"`.

- `Upsert { path: RepoPath, kind: EntryKind, blob: ObjectId }`: create or replace a file. JSON
  `{"op":"upsert","path":...,"kind":...,"blob":...}`. `kind` is never `Tree` (callers uphold it; the type does not check).
- `Delete { path: RepoPath }`: remove a file. JSON `{"op":"delete","path":...}`.
- `path(&self) -> &RepoPath` (`#[must_use]`) returns the path of either variant.

**`CreateChangeset`**: `Debug, Clone, PartialEq, Eq`, serde, `#[non_exhaustive]`. Public fields in this order:
`parents: Vec<ObjectId>`, `changes: Vec<Change>`, `author: String`, `message: String`, `metadata: BTreeMap<String, String>`
(`#[serde(default)]`, so absent in input means empty; it is always written). `new(parents, changes, impl Into<String>
author, impl Into<String> message)` builds one with empty metadata (`#[must_use]`).

**`Changeset`** (a stored changeset): `Debug, Clone, PartialEq, Eq`, serde, `#[non_exhaustive]`. Public fields in
order: `parents`, `changes`, `author`, `message`, `created_at: u64` (milliseconds since the Unix epoch), `metadata:
BTreeMap<String, String>` (no serde default: it is required in input). `from_request(CreateChangeset, created_at: u64)
-> Self` (`#[must_use]`) copies the request's fields and sorts `changes` ascending by path (stable for equal paths).

**`ChangesetInfo`**: `Debug, Clone, Copy, PartialEq, Eq`, serde, `#[non_exhaustive]`. Fields `id: ObjectId`, `lsn: u64`
(position in the log), `root_tree: ObjectId`. `new(id, lsn, root_tree)` (`#[must_use]`).

**`ChangesetRecord`**: `Debug, Clone, PartialEq, Eq`, serde, `#[non_exhaustive]`. Fields `info: ChangesetInfo` and
`changeset: Changeset`, **both flattened** into one JSON object: the object holds `id`, `lsn`, `root_tree`, `parents`,
`changes`, `author`, `message`, `created_at`, `metadata` side by side. `new(info, changeset)` (`#[must_use]`).

**`ChainItem`**: `Debug, Clone, PartialEq, Eq`, serde, `#[non_exhaustive]`. Fields `changes`, `author`, `message`,
`metadata` (default empty when absent). `new(changes, impl Into<String>, impl Into<String>)` with empty metadata.

**`CreateChain`**: same derives and attribute. Fields `parents: Vec<ObjectId>` (the first changeset's parents) and
`changesets: Vec<ChainItem>`. `new(parents, changesets)`. At most 1,000 items and at least one is a rule the engine
enforces, not this type.

**`ChainCreated`**: same derives and attribute. Field `changesets: Vec<ChangesetInfo>`. `new(changesets)`.

## `transfer`: `FetchObjects`, `StoredObjects`

Both `Debug, Clone, PartialEq, Eq`, serde, `#[non_exhaustive]`, one field `ids: Vec<ObjectId>` and `new(Vec<ObjectId>)`
(`#[must_use]`). `FetchObjects` names the objects wanted, in the order wanted; `StoredObjects` lists the ids computed for
an upload, in upload order.

## `server`: `ServerInfo`

`Debug, Clone, PartialEq, Eq`, serde, `#[non_exhaustive]`. Fields `server_version: String` and `protocol_version:
(u32, u32)` (a JSON array of two numbers). `new(impl Into<String>, (u32, u32))` (`#[must_use]`).

## `failure`: `ErrorBody`

`Debug, Clone, PartialEq, Eq`, serde, `#[non_exhaustive]`. Fields in order: `code: String`, `message: String`,
`paths: Vec<RepoPath>` (`#[serde(default, skip_serializing_if = "Vec::is_empty")]`: absent when empty, empty when
absent), `processed: Option<bool>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`).
`new(impl Into<String> code, impl Into<String> message)` has no paths and `processed` `None`. Builders (both
`#[must_use]`, taking and returning `self`): `with_processed(bool)` sets `Some`, and `with_paths(Vec<RepoPath>)` sets the
paths. `processed == Some(false)` means a tier refused before forwarding, so a write may be repeated; absent means unknown.

## `refs`: `RefValue`, `ListRefs`, `RefPage`, `UpdateRef`

- **`RefValue`**: `Debug, Clone, PartialEq, Eq`, serde, `#[non_exhaustive]`; fields `name: String`, `target: ObjectId`,
  `version: u64`; `new(impl Into<String>, ObjectId, u64)`.
- **`ListRefs`**: `Debug, Clone, Default, PartialEq, Eq`, serde, `#[non_exhaustive]`; three optional fields, each
  `#[serde(default, skip_serializing_if = "Option::is_none")]`: `prefix: Option<String>`, `limit: Option<u32>`,
  `after: Option<String>`. `new()` is the default (`#[must_use]`). The prefix matches whole path segments.
- **`RefPage`**: `Debug, Clone, PartialEq, Eq`, serde, `#[non_exhaustive]`; fields `refs: Vec<RefValue>` and `next:
  Option<String>` (skipped when `None`, default `None`); `new(Vec<RefValue>, Option<String>)`.
- **`UpdateRef`**: `Debug, Clone, Copy, PartialEq, Eq`, serde, `#[non_exhaustive]`; fields `expected: Option<ObjectId>`
  and `new: ObjectId` (**both always written**; `expected` is `null` when the ref must not exist);
  `new(Option<ObjectId>, ObjectId)`.

## `version`

`pub const PROTOCOL_VERSION: (u32, u32) = (1, 8);` (this value is bumped by other work; tests must not pin it except
through the rule below). `pub fn is_compatible(server: (u32, u32)) -> bool` (`#[must_use]`): a client of
`PROTOCOL_VERSION` can bind to a server when the majors are **equal** and the server's minor is **at least** the
client's. A private helper takes the client version explicitly so the rule can be tested without the constant.

## Crate root

`lib.rs` declares, as public modules, `access`, `blame`, `changeset`, `daemon`, `diff`, `failure`, `history`, `object`,
`path`, `rebase`, `refs`, `server`, `snapshot`, `transfer`, `tree`, `version`, and re-exports every public item of every
module at the crate root (so `graftwood_proto::ObjectId` and `graftwood_proto::object::ObjectId` are the same type). The
re-export list must keep every name the crate exports today, including those of the modules not in scope: build the
crate before and after and compare `cargo doc` item lists. The crate documentation says what the crate is for, what it
holds (the vocabulary types and the protocol version), what it deliberately does not (no transport, no runtime, no
behavior, and why: a client that only makes calls links it alone), and shows a short runnable example that builds a
changeset request and round-trips it through JSON.

## `README.md` and `Cargo.toml`

The README tells a reader who has not seen the project what the crate is, what is in it, how to use it in three or
four lines, and what it does not do. `Cargo.toml` keeps the package fields inherited from the workspace
(`version`, `edition`, `rust-version`, `license`, `repository` as `.workspace = true`), `description`, `documentation`
(`https://docs.rs/graftwood-proto`), `readme = "README.md"`, `keywords` (at most five, including `vcs`,
`source-control`, `monorepo`, `protocol`), `categories = ["development-tools"]`, the `[lints] workspace = true`, the
dependency on `serde` (workspace) and the dev-dependency on `serde_json` (workspace), each with a short comment saying
why it is there and that nothing in the library pulls in a transport, an async runtime, an HTTP client, or a native
library (a CI step asserts it).

## Acceptance

- `crates/graftwood-proto/tests/contract.rs` (given) passes.
- Every public item documented; `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps -p graftwood-proto` clean; doc examples
  compile and run.
- Unit tests in each module's `test.rs`, behavioral names, covering the failure paths; every source file at least 90%
  line coverage under `cargo llvm-cov` for this crate.
- The four contract commands of `AGENTS.md` pass for the whole workspace.
