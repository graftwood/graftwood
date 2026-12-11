# graftwood-proto

The vocabulary that Graftwood clients and servers speak to each other. If a
value crosses a process boundary, its type is defined here, together with the
JSON form it takes on the wire.

## What is inside

- Identity and naming: `ObjectId` (a 32-byte content hash with a 64-digit
  lowercase hex text form), `ObjectKind`, and `RepoPath` (a validated,
  relative, `/`-separated path).
- Content: `TreeEntry`, `EntryKind`, `Change`, and the changeset payloads
  (`CreateChangeset`, `Changeset`, `ChangesetInfo`, `ChangesetRecord`, and the
  chain types).
- Plumbing: refs (`RefValue`, `ListRefs`, `RefPage`, `UpdateRef`), object
  transfer, `ServerInfo`, and `ErrorBody`.
- Request and response payloads for history, diffs, blame, snapshots, rebasing,
  access control, and the per-machine daemon.
- `PROTOCOL_VERSION` and `is_compatible`, the rule a client uses to decide
  whether it can talk to a server.

## Using it

```rust
use graftwood_proto::{Change, CreateChangeset, RepoPath};

let path = RepoPath::new("docs/intro.md").unwrap();
let request = CreateChangeset::new(vec![], vec![Change::Delete { path }], "me", "drop intro");
let json = serde_json::to_string(&request).unwrap();
let back: CreateChangeset = serde_json::from_str(&json).unwrap();
assert_eq!(back, request);
```

## What it does not do

There is no transport, no async runtime, no I/O, and no behavior beyond
validating and converting the values it holds. Anything that hashes, stores,
or answers a request lives in the engine crate. Keeping this crate that small
means a program that only makes calls can depend on it alone.
