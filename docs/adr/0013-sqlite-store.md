# 0013: SQLite store

Status: Accepted. Roadmap: 2.4. Proposed while building Phase 2 and accepted after review.

## Decision
`SqliteStore` implements the changeset log, ancestry index, ref store and derived-data store on one SQLite database file (ADR 0003 chose SQLite first). It is a single type behind several traits, so one transaction can cover related writes.

- **One file, all repositories.** Tables are keyed by repository name first. IDs are stored as 32-byte blobs and repository names as text.
- **WAL mode, `synchronous=FULL`, and `fullfsync` on macOS.** A write that returned has reached disk. On macOS a plain `fsync` does not flush the drive cache, so the full flush is requested explicitly. Readers do not block the writer.
- **Writes use `BEGIN IMMEDIATE`.** The write lock is taken before any check, so an append's existence check, parent check, sequence number and insert are atomic and serialized across threads and across processes sharing the file. A busy lock waits up to 30 seconds.
- **Sequence numbers are `MAX(seq) + 1` inside that transaction.** A rejected append never uses a number, and the numbers have no gaps.
- **Schema versioning with `PRAGMA user_version`.** Migrations are an ordered list of functions, each run in its own transaction. A migration that has shipped is never edited. A database with a newer version than the code knows is refused with a clear error.
- **One connection behind a mutex.** SQLite allows one writer at a time anyway, and a single connection keeps the code simple. Reads wait their turn behind it. If read concurrency matters, a pool of read-only connections can be added without changing the API.
- **Stored changesets are the canonical encoding.** They are verified against their ID when read back, so a damaged row is reported as an integrity error and never returned.

## Consequences
- The store is as durable as SQLite on the host filesystem, and as slow as a flush per write on a laptop. Batch appends are a possible later optimization.
- A single file limits scale to one machine, which matches ADR 0003: Postgres is the next backend, behind the same traits and the same conformance suite.
- `rusqlite` is built with its bundled SQLite, which needs a C compiler, as `zstd` already does.

## Open
Whether to pool read connections, and how large the log can grow before append latency matters, need benchmarks (task 8.9).
