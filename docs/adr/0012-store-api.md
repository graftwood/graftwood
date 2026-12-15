# 0012: Store API

Status: Accepted. Roadmap: 2.1. Proposed while building Phase 2 and accepted after review.

## Decision
The storage layer is five small traits in `graftwood-store`: `BlobStore`, `ChangesetLog`, `AncestryIndex`, `RefStore` and `DerivedStore`. Their shared rules:

- **Synchronous and thread-safe.** Methods take `&self`, return `Result<_, StoreError>`, and every trait is `Send + Sync`. The server calls them from worker threads. SQLite and the filesystem block anyway, and the S3 backend uses a blocking HTTP client, so an async API would add nothing and would pull the async runtime into this crate.
- **Repository-scoped.** Every method takes a `RepoId` and treats repositories as fully separate namespaces: no shared blobs, and each repository numbers its own logs from 1 (ADR 0004). Repositories exist implicitly, with no create step.
- **Idempotent, content-addressed writes.** Writing a blob or changeset that is already present succeeds and changes nothing. Appending returns the existing log entry and `is_new = false`.
- **Parents first.** A changeset can only be appended after all its parents. This keeps the log in topological order, so generation numbers are computed as changesets arrive.
- **Verified reads.** Blobs and changesets are checked against their IDs when read back (task 1.7), so a corrupted store reports an error and never returns wrong data.
- **No silent failures in compare-and-swap.** `RefStore::compare_and_swap` returns `Updated`, `Unchanged` or `Mismatch { current }`. A lost race is an expected outcome, not an error. Deleting a ref is a swap to `None`.
- **Logs are readable by position.** The changeset log and the ref-update log both number entries from 1 and can be read forward from any position. That is how derived data is backfilled and how subscribers learn a ref moved.
- **Derived data is opaque and versioned.** Values are bytes keyed by kind, version and changeset, so several versions coexist while a new one is backfilled.

A shared conformance suite (`graftwood_store::conformance`) holds the contract as executable checks, including concurrent writers, and every backend must pass it.

## Consequences
- A backend implements only the traits it can serve. The filesystem and S3 backends are `BlobStore`s, and SQLite serves the other four.
- If the server later needs an async interface, a thin wrapper over these traits (running calls on a blocking thread pool) provides it without changing any backend.
- Blob and changeset garbage collection (task 8.4) will need delete operations, which are not part of this API yet.

## Open
Whether repositories need an explicit create step, for quotas or permissions, is a question for Phase 7.
