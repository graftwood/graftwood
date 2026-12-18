# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Repository state

The repo is a freshly scaffolded Rust Cargo workspace (edition 2024). `core` implements the Phase 1 data model (IDs, paths, trees, changesets, canonical encoding, blob framing, integrity checks), `store` implements the Phase 2 storage layer (traits, an in-memory store, a filesystem blob store, SQLite and S3 backends), `server` implements the Phase 3 write path and queries as a library (creating, landing, merging, rebasing and reverting changesets, trees, diffs, history, ref subscriptions) and the Phase 4 derived data (skip lists, path history, blame, copy detection, path search), `proto` holds the `ObjectService` trait, the API data types and the wire protocol codec, `client` is the client library (connection, object cache, fetching, config, working copies), `cli` is the `gw` command line, `server` also runs as the `graftwood-server` process, and `cache` and `daemon` run the `tier` crate as the regional cache and the per-node daemon (Phases 3, 4, 5 and 6 are complete, Phase 7 (authentication, permissions, CI interfaces, compatibility) is complete, Phase 8 (operations and hardening: probes and drain, metrics and tracing, quotas, garbage collection, fsck, backup and restore, simulation, fuzzing, benchmarks, example deployments, soak) is complete).

Progress is tracked in `ROADMAP.md`. When you finish a roadmap item, check it off in the same change. Project skills in `.claude/skills/` (`roadmap`, `adr`) describe how to update the roadmap and record decisions.

A project hook (`.claude/settings.json`) runs `cargo fmt --all` and `cargo clippy --workspace --all-targets -- -D warnings` after every edit to a `.rs` file. It reformats the file on disk, so re-read a file before editing it again if an edit fails to match. Clippy failures are reported back and must be fixed.

### Pull requests
`main` is protected: every change lands through a pull request, and the CI checks (`build, lint, test` on Linux and macOS, plus `cargo-deny`) must pass. Never commit or push to `main`.

Manage branches and PRs with the `gh-stack` skill (`gh stack`), even for a single-layer change. Create the stack before writing code, and put each dependent concern in its own layer, bottom to top. Use the non-interactive forms from the skill (`gh stack init <branch>`, `gh stack add <branch>`, `gh stack submit --auto --open`, `gh stack view --json`, `gh stack merge <target> --yes`) and never the bare interactive ones. Name branches after the roadmap task, for example `1.1-hashing`, and put the task ID in each PR title. Keep a layer small enough to review on its own, and check the task off in `ROADMAP.md` in the layer that finishes it.

### Commands
- `cargo build` / `cargo clippy --all-targets` / `cargo fmt --check`
- `cargo test` runs all tests, and `cargo test -p graftwood-core <name>` runs a single test. There are no tests yet.

### Workspace layout (`crates/`)
- `core` (lib): objects, changesets, refs, derived-data trait. Everything else depends on it.
- `git` (lib): the git reader for import (ADR 0070): streams commits in topological order through `git rev-list --topo-order --reverse` and one long-lived `git cat-file --batch`, one commit at a time. `diff-tree -z --no-renames` gives the first-parent changes; translation maps modes, author, message and time and applies the unrepresentable-content policy (ADRs 0067 and 0069). Blobs are read with the size limit and deduplicated by git object ID. Only `main` and `release/*` branches become refs; other branches and tags are reported (ADR 0071).
- `proto` (lib): `ObjectService` trait (fetch changesets, root trees, trees and blobs, all per repository). The server implements it, and the cache and daemon are meant to implement it identically.
- `store` (lib): the storage traits (`BlobStore`, `ChangesetLog`, `AncestryIndex`, `RefStore`, `DerivedStore`, `GitCommitMap`) and their backends: `MemoryStore`, `FsBlobStore`, `SqliteStore` and `S3BlobStore`. Every call takes a `RepoId`. See ADR 0012.
- `server` (lib plus a stub bin): the `Server<B, M>` over a blob store and a `MetaStore`. It does no networking, so a transport calls into it. Operations are grouped by file: `create` (changesets), `tree_ops` (applying changes, `tree_at`), `refs` and `signal` (ref moves and subscriptions), `graph` (ancestry, merge bases), `diff`, `merge` and `merge_op`, `rebase`, `land`, `revert`, `history`, `unlanded`, `service` (`ObjectService`). ADRs 0015 to 0019 explain the rules.
- Derived data (Phase 4, ADRs 0023 to 0028): `derive` is the framework (`DerivedType`, lazy `derived::<T>()`, `with_eager::<T>()`, written back to the store, recursive from parents and iterative), `backfill` has backfill/verify/recompute, and each type is a module: `skiplist` (jump pointers that speed `graph`'s `is_ancestor` and `merge_bases`), `path_history` (a bloom-filter `PathIndex` and the paged query), `blame` (with `linediff`), `copies`. `search` is path-glob search over a tree, with no index. Queries use stored derived data where it exists and walk where it does not, so they are correct on an unindexed repository, and each fast path has a plain walk kept as a test oracle (`*_walk`). Bump a type's `VERSION` whenever its computation or encoding changes. `crates/server/tests/phase4.rs` is the Phase 4 end-to-end test.
- `client` (lib): the blocking `Client` (TCP, TLS, unix socket), which verifies blobs against their IDs, and the rest of what a client needs, as modules: `cache` (a bounded, verified disk cache), `fetch` and `parallel` (trees then blobs, only what is missing; several connections with retries and coalesced requests), `virtualfs` (a lazy, read-only view of a revision, served over NFS by `gw mount`), `config` (layered settings and server addresses), `ignore` (`.gwignore`), `textmerge` (three-way merge by lines) and `workcopy` (the `.gw` state database, checkout, sparse checkouts, status, the file watcher, commit, update with conflicts, restore). Everything fetched is verified against its ID, and the working copy never trusts a file's time over its content. Tests: unit tests, `tests/e2e.rs` and `tests/workcopy.rs` against a real in-process server (shared helpers in `tests/common`).
- `cli` (bin `gw`): thin commands over `client`. Every command returns a `Report` (text and JSON), failures carry an exit code and a `next` step, and `--json` makes stdout one document. `docs/cli.md` is the reference, `gw schema` prints the JSON shapes, and `tests/cli.rs` checks every command's output against them. `gw skill install|print` ships `skills/gw/`, which is compiled into the binary.
- `skills/gw/` (not a crate): the agent skill. `crates/cli/tests/skill.rs` fails if it mentions a command or flag `gw` lacks or if its `gw-session` examples stop working, so change it in the same PR as any command change. `crates/skill-eval` measures whether agents use it well (`docs/skill-eval.md`).
- `net` (lib): the transport every tier uses (framing, connection handling, limits, TLS, the health endpoint and its `/metrics`) behind a `Handler` trait. `auth` makes each connection one `Identity` (ADR 0047): `TokenAuth` reads a reloadable file of hashed tokens, `Handler::handle_as` receives the identity, and `graftwood-server token new` issues tokens. `server::net` re-exports `net`, and `server::process` (config, health endpoint, `main`) make the server a process. `docs/wire.md` specifies the protocol, `docs/server.md` the server configuration, `docs/tiers.md` the cache and daemon, and ADRs 0020 to 0022 and 0047 explain the choices. `crates/server/tests/process.rs` runs the real binary.
- `tier` (lib): everything the cache and daemon share (ADRs 0042 to 0046). `role` (strict tiering, checked on every connection: a daemon talks only to a cache, a cache only to a server), `upstream` (pooled, retried connections to the tier above), `handler` (`ReadHandler` serves operations 0 to 4 identically to the server and refuses the rest; `tests/identical.rs`), `cache` (`CachingReader`: read-through with request coalescing and an in-flight limit), `store` (`MemoryStore`, a segmented LRU with a hard byte bound, and the `ObjectStore` trait), `disk` (the daemon's `DiskStore`: trees and blobs on the client's `DiskCache`), `warm` (snapshot of recently read revisions and the background warm start), `metrics` (hit rate and `/metrics`) and `process` (config and the runner both binaries share). Tests: `identical`, `cache`, `herd`, `daemon`, `warm`, `hitrate`, `isolation` (a cache outage and cold restart must not load the server) and `fallback` (client side).
- `client::tiers` (`Fallback`): object reads go daemon, then cache, then server, moving outward on any failure and leaving a failed tier alone for a few seconds; configured by `daemon`/`GW_DAEMON` (also found at the default socket) and `cache_tier`/`GW_CACHE_TIER`. The CLI reads objects through it and sends everything else to the server.
- `server::webhook` delivers ref updates to HTTP endpoints, signed, in order and at least once, from a position kept on disk (ADR 0050, `crates/server/tests/webhook.rs`).
- `automation` (lib plus bins `graftwood-bisect` and `graftwood-autorevert`): example automations built on the API only (`docs/automation.md`); `crates/automation/tests/automation.rs` runs the real binaries against a real server.
- `server::gate`: `RefGate`, asked before a ref moves or is deleted; `Gates` asks configured HTTP endpoints for `release/*` and the like (ADR 0051, `crates/server/tests/gate.rs`, which also lands 16 changes at once). `limits.max_land_attempts` bounds how long one landing absorbs lost races.
- Compatibility (ADR 0052, `docs/compatibility.md`): protocol versions are negotiated and kept (`SUPPORTED_VERSIONS`, `DEPRECATED_VERSIONS`); adding an operation means a new version and a row in the page's table, which a `graftwood-proto` test checks against the code; `crates/client/tests/compat.rs` sends every operation at every supported version. Within a version only new error codes and new JSON fields may be added.
- `access` (lib): the permission `Policy` (rules by identity, repository and directory; deepest rule wins, denial beats allowance on one directory) and `PolicyFile` (reloads on change). `server::access::Guarded` enforces it on every request; `server::placement` records where each tree and blob has been put (`PlacementStore`), which is how reads by ID are checked (ADR 0048). `crates/client/tests/permissions.rs` is the enforcement test and `crates/cli/tests/phase7.rs` is the Phase 7 exit test (real `gw` through real tiers). Tiers enforce it too (ADR 0049): `ReadHandler::with_policy` serves only callers who may read all of the repository, and `crates/tier/tests/permissions.rs` checks that a cache does not hand out what someone else's read left in it.
- Operations (Phase 8): `net::metrics` counts every request by operation, error code and latency for all three tiers (ADR 0053, series `graftwood_wire_*` at `/metrics`), requests are logged inside a `request{peer, who, op, id}` span, `/livez` and `/readyz` are separate and `limits.shutdown_delay_secs` drains before closing. `net::limiter` enforces per-identity rate limits and quotas in the transport (`[quota]`, `RateLimited` error 20, ADR 0054).
- `deploy/` holds example deployments (production configurations, hardened systemd units, Kubernetes manifests, a compose file; ADR 0062). `crates/{server,cache,daemon}/tests/deploy.rs` run every example configuration through the real binary's `check-config` and check the units and manifests agree with the configuration (ports, probes, drain and grace times).
- `benchmarks/` and `graftwood-compare` (ADR 0064): the chart in the README is drawn by `crates/bench/src/compare/render.rs` from `benchmarks/results.json`, which holds every timing of `gw` and `git` on the same synthetic repositories. Never edit the SVG by hand: rerun `cargo run --release -p graftwood-bench --bin graftwood-compare -- --out benchmarks` (about twenty minutes) or `--render-only` to redraw from the saved data. Report what it measures, including where `gw` loses.
- Uploading many blobs (protocol version 3, ADR 0065): `Client::upload_blobs` batches, the server checks every frame before writing any, and `BlobStore::put_frames` shares one disk flush across the batch (`FsBlobStore`: plain `fsync` per file, then one full flush, via `rustix`). Keep a single sync per batch, not per blob.
- `bench` (lib plus bin `graftwood-bench`, ADR 0061 and 0063, `docs/benchmarks.md`; `crates/bench/tests/phase8_exit.rs` is the Phase 8 exit test, a soak with a backup taken under load that is restored and checked): builds a server, cache and daemons on durable stores in one process and measures merge rate, checkout latency and throughput, and tier hit rates against the design targets. Use a release build; `cargo test -p graftwood-bench` runs a small version.
- `fuzz` (lib plus bin `graftwood-fuzz`, ADR 0060): a seeded mutation fuzzer for the decoders, path parsing, cursors and the request handlers (plain and behind a policy), on stable Rust. `cargo test -p graftwood-fuzz` runs a short pass and replays `crates/fuzz/corpus`; a failing input goes in the corpus. `.github/workflows/fuzz.yml` runs it weekly.
- Simulation (ADR 0058): `crates/server/src/simulation.rs` drives the write path on a store that fails on demand, and `crates/tier/tests/simulation.rs` drives a server, cache and daemon through restarts and refusals, both from a seed against a model (`GW_SIM_SEED=n` replays one, `GW_SIM_SEEDS=n` runs n). The first run found the merge bug of ADR 0059.
- `server::backup` backs up and restores (`graftwood-server backup`/`restore`, ADR 0057, `docs/operations.md`): the database is snapshotted before the blobs are copied, restore refuses to overwrite and then runs `fsck`. The rehearsal is `a_backup_taken_while_serving_restores_to_a_server_that_serves_it` in `crates/server/tests/process.rs`.
- `server::fsck` checks a repository without changing it (`graftwood-server fsck`, ADR 0056; `crates/server/tests/fsck.rs` damages each kind of object and checks it is named).
- `server::gc` collects garbage by mark and sweep (`graftwood-server gc`, ADR 0055): roots are every ref and every value a ref ever had, unlanded changesets go after a retention period, and blobs and trees nothing uses go after a grace period. The store side is `Reclaim` (changesets, trees) and `BlobStore::{list_blobs, delete_blob, touch}`; `crates/server/tests/gc.rs` is the test.
- `cache`, `daemon` (bins): `graftwood_tier::process::main(role)`, configured by TOML plus `GRAFTWOOD_*` environment variables; process tests in `crates/cache/tests` and `crates/daemon/tests`.
- `cli` (bin `gw`): the client.

Storage backends must pass the shared suite in `crates/store/src/conformance.rs`: call it from the backend's own tests. `crates/store/tests/crash.rs` kills child processes mid-write and checks recovery, so it spawns processes and takes several seconds. SQLite schema changes are new entries at the end of `MIGRATIONS` in `crates/store/src/sqlite/mod.rs`, never edits to an existing one. To exercise the S3 backend against a real service, set `GRAFTWOOD_TEST_S3_ENDPOINT` (for example to a local VersityGW, as in the `s3` job of `.github/workflows/ci.yml`). Without it those tests use an in-process fake server and skip the rest.

Server tests build histories with the helpers in `crates/server/src/testutil.rs` (`make` creates a changeset through the real API with uploaded blobs, and `faulty_server` injects store failures). Anything that creates a changeset from a tree difference must go through `Server::create_changeset`, so every changeset obeys the same validation. `crates/server/tests/phase3.rs` is the end-to-end script and also runs against durable stores. API types (`NewChangeset`, `LandOutcome`, ...) live in `proto`, not in `server`. The wire format is pinned by golden bytes in `crates/proto/src/wire/tests.rs`: a failure there means the protocol changed.

Third-party dependencies are added per crate with `cargo add` and must pass `cargo deny check`. The byte-level object format is specified in `docs/encoding.md`. `crates/core/tests/golden.rs` pins exact bytes and IDs: if a golden test fails, an ID or encoding changed. Revert the change or treat it as a format change (new format version or hash context, plus an ADR). Never regenerate the vectors just to make tests pass. IDs are `[u8; 32]` BLAKE3 hashes. Design decisions are recorded as ADRs in `docs/adr/` (hash, RPC, metadata store, multi-repo model, canonical encoding, blob store, platforms, CLI name). Read them before changing those areas.

## Project: graftwood

graftwood is an implementation of Anthropic's **Scion**, a centralized, service-oriented version control system, as described in https://www.anthropic.com/research/redesigning-source-control. The notes below come from that page. They are the design target, not a description of existing code. Scion's source is not public, so treat the unspecified items below as open design decisions.

### Design principles
- **Clients are always online.** They fetch on demand and keep only a bounded local object cache.
- **Client-server asymmetry.** The server answers history and blame queries, creates commits, and performs merges and rebases. The client lays out the working copy, watches the filesystem, and provides ergonomics.
- **Source control as a service.** Every query is exposed through an API, so jobs (bisect, revert, CI) need no local repo.
- **Horizontal scalability.** No component holds a fully materialized copy. There are no packfiles, so no repo maintenance.
- **Cheap, lock-free commits.** Cost scales with change size, not repo size. Refs are discouraged except for main and release branches.
- **Optional, sparse working copy.** Sparse checkouts (requested directories only) and virtualized checkouts (files materialized on demand) are central. Writes can go through the API with no checkout.

### Data model
- **Changeset** is the unit of work and an entry in a write-ahead log. It stores the files changed relative to its first parent, plus content-addressed pointers to compressed blobs. It does not point to a tree as a git commit does. Changesets are created server-side.
- **Refs** are separate from changesets. Moving a ref is a compare-and-swap on a single row (Scion uses Spanner).
- **Derived data** is everything outside the changeset: file blame, path history, and skip lists for the commit graph. Each type is defined recursively from its parents' values. Types can be computed eagerly or deferred, and internals can change without changing the client. Copy-detection indices and path-based search were added later.
- Blobs live in content-addressed, immutable blob storage.

### Protocol and fetch model
- The client (`scn` in Scion) does not tell the server what it already has. Starting from a root tree, it requests missing trees recursively, then blobs.
- Every request is for an immutable, content-addressed object, so any cache can answer it. Fetches are resumable, with no giant packfile response.
- Sparse and virtualized checkouts need no special protocol support, because the client never requests trees it does not want.

### Components (three tiers, identical RPCs)
- **server** (`scion-server`) is authoritative. It serves APIs for changesets, diffs, merge bases and blobs, and it computes derived data on the fly.
- **cache** (`scion-cache`) is a regional tree and blob cache. It serves objects from memory in the daemon's disk format. On a miss it asks the server.
- **daemon** (`scion-daemon`) runs one per node and the client talks to it over a socket. It shares objects across jobs on the node and talks only to the regional cache.
- Tiering is strictly enforced to isolate failure domains. A cache failure must not overwhelm the servers. Each tier keeps a cache hit rate above 99% and holds no long-lived state.

### Workflows
- Commits, rebases and merges happen server-side, so there is no push.
- CI can ask the server for a diff against a merge base, history, blame, and merge-base computation without a checkout.
- There is no global merge-queue lock. Scion relies on post-merge and pre-deploy testing instead, and conflicts are resolved afterward.
- Code review (Antique in Anthropic's setup) is a separate system and out of scope unless decided otherwise.

### Access control and testing
- Permissions can be applied per directory, so sensitive code doesn't force splitting the monorepo.
- Scion is tested with hermetic simulations of infrastructure and source-control interactions, fuzzing, and rate limiting.

### Not specified by the source (open design decisions)
- CLI commands and syntax, wire format, RPC schemas, and on-disk or database schemas.
- Merge and rebase algorithms and conflict semantics.
- The permission model and how it is enforced.
- How the client monitors the filesystem, and its local cache bounds.
- Git interoperability. The page only mentions a one-way git-to-Scion ingestion pipeline used for migration.
- The ref API and ref types beyond main and release branches.

### Scale targets from the source
About 2,500 merged changes per day in May 2026 and over 30,000 by September. Main-branch history of almost 100 GB. About 25 million CI checkouts per day.
