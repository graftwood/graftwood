# Compatibility and versioning

What a graftwood component promises to keep working across versions, and how a change that breaks it is made. The decisions are in ADR 0052. Where this page has a table, a test checks it against the code, so it cannot drift.

## What is versioned

| Surface | How it is versioned | A change that breaks it |
|---|---|---|
| The wire protocol (client, tier and server) | An integer, negotiated in the hello | A new protocol version, and the old one is kept for the support window |
| Object formats (IDs, trees, changesets, blobs) | Format versions and hash contexts (`docs/encoding.md`) | Never edited in place: a new format version and an ADR |
| The SQLite schema | A numbered migration list | New migrations at the end only; a newer database is refused by an older binary |
| `gw --json` output | `schema`, an integer in every document (`gw schema`) | A new schema number |
| Webhook and gate payloads | `version`, an integer in every payload | A new version |
| Configuration files | Keys; unknown keys are errors | A deprecation period (below) |
| Token, policy, snapshot and webhook state files | A version line, or a documented format | A new version, with the old one still read |

## The wire protocol

Supported protocol versions: `1`, `2`, `3`, `4`, `5`.
Deprecated protocol versions: none.

A client and a server speak the highest version both offer. Every supported version keeps working: a version 1 client works against a version 3 server, and a version 3 client against a version 1 server except for the operations that need a later version, which the client library refuses to send and a server answers with `BadRequest` ("needs protocol version") without closing the connection. Each operation exists from the version that added it:

| Operation | Name | From version |
|---|---|---|
| 0 | Ping | 1 |
| 1 | GetChangeset | 1 |
| 2 | GetRootTree | 1 |
| 3 | GetTree | 1 |
| 4 | GetBlob | 1 |
| 5 | UploadBlob | 1 |
| 6 | MissingBlobs | 1 |
| 7 | CreateChangeset | 1 |
| 8 | GetRef | 1 |
| 9 | ListRefs | 1 |
| 10 | MoveRef | 1 |
| 11 | DeleteRef | 1 |
| 12 | RefUpdates | 1 |
| 13 | Land | 1 |
| 14 | Merge | 1 |
| 15 | Rebase | 1 |
| 16 | RebaseStack | 1 |
| 17 | Revert | 1 |
| 18 | History | 1 |
| 19 | DiffChangesets | 1 |
| 20 | DiffAgainstMergeBase | 1 |
| 21 | MergeBases | 1 |
| 22 | IsAncestor | 1 |
| 23 | IsLanded | 1 |
| 24 | ListUnlanded | 1 |
| 25 | PathHistory | 2 |
| 26 | Blame | 2 |
| 27 | CopiesIn | 2 |
| 28 | SearchPaths | 2 |
| 29 | UploadBlobs | 3 |
| 30 | ChangesetsForGit | 4 |
| 31 | GitForChangesets | 4 |
| 32 | RecordGitCommits | 4 |
| 33 | CanReadAll | 5 |

Within a version these may change, and nothing else may:

- **New error codes** may be added. A receiver that does not know a code treats it as `Internal` (`docs/wire.md`), so an older client sees a failure it cannot name, never a crash.
- **New fields in JSON documents** (the CLI's output, webhook and gate payloads) may be added. Readers ignore fields they do not know.

Everything else is a new version: a new operation, a changed field in an existing one, a changed reply. The old encodings are pinned by golden bytes (`crates/proto/src/wire/tests.rs`), and `crates/client/tests/compat.rs` runs every operation over a connection of each supported version against the current server.

## Support window and deprecation

A protocol version is removed only after it has been **deprecated for at least two releases**. Deprecating is listing it in `DEPRECATED_VERSIONS` (`graftwood-proto`) and on the "Deprecated protocol versions" line above: from then on a server logs a warning with the client's name each time a client negotiates it, so operators can find what still uses it. A configuration key, a CLI flag or a JSON field is deprecated the same way: kept working, documented as deprecated here, and removed no sooner than two releases later. Until the first stable release the project is `0.x`, and the same procedure applies so the habit exists before it matters.

## Upgrading

Deployments upgrade in this order, each step safe for the next to lag behind:

1. **The server.** It migrates its database forward on start. There is no downgrade: an older server refuses a database a newer one has migrated, so take a backup first (Phase 8).
2. **Caches and daemons.** They speak the object reads of version 1, which every server keeps.
3. **Clients.** Any client whose versions overlap the server's works.

Servers and tiers of different releases can run side by side while this goes on.

## Configuration

New settings have defaults, so an old configuration file keeps working with a new binary. A new binary reading a configuration written for an even newer one fails on the key it does not know, with its name, rather than ignoring it (a misspelt key and a newer key look the same, and ignoring either is worse).
