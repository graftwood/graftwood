# graftwood roadmap

Tracks progress toward a Scion-style centralized version control system (see `CLAUDE.md` for the design source). Check items off as they land and note the commit or PR beside them.

Legend: `[x]` done, `[~]` in progress, `[ ]` not started, `[-]` dropped (keep the line and say why). Task IDs (`3.4`) are stable, so reference them in commits. "Depends" lists the tasks that must land first.

## Phase 0: Foundations
Goal: settle the decisions every later phase builds on.
Exit criteria: ADRs written for 0.4 to 0.9 (done), CI green on an empty test suite (0.10).

- [x] 0.1 Repo, LICENSE, `CLAUDE.md`
- [x] 0.2 Cargo workspace scaffold (`core`, `proto`, `store`, `server`, `cache`, `daemon`, `cli`)
- [x] 0.3 Scion feature extraction recorded in `CLAUDE.md`
- [x] 0.4 Decide the hash function (BLAKE3, ADR 0001), ID encoding (hex or base32) and domain separation between blob, tree and changeset hashes
- [x] 0.5 Decide the serialization format (a canonical, stable encoding is required because it feeds hashes) and the RPC framework (custom framing over tokio, ADR 0002; hand-written canonical binary encoding, ADR 0005)
- [x] 0.6 Decide the metadata store (Spanner stand-in: SQLite then Postgres, decided, ADR 0003) and the blob store (local FS, then S3-compatible, ADR 0006)
- [x] 0.7 Decide the repository model (multi-repo in one service, ADR 0004). This affects every key and API.
- [x] 0.8 Decide platform support (macOS, Linux; Windows or not), path encoding, case sensitivity, symlinks and executable bits (Linux and macOS, UTF-8, case-sensitive, ADR 0007)
- [x] 0.9 Decide the CLI name (`gw`, ADR 0008)
- [x] 0.10 CI: build, clippy, fmt, test, plus `cargo deny` (`.github/workflows/ci.yml`, `deny.toml`)
- [x] 0.11 Add the `docs/adr/` directory and record each decision above

## Phase 1: Core data model (`core`)
Goal: canonical, hashable objects with no I/O.
Exit criteria: round-trip and hash-stability tests pass, and golden test vectors are committed.
Depends: 0.4, 0.5, 0.8.

- [x] 1.1 Hashing module and `BlobId` / `TreeId` / `ChangesetId` constructors
- [x] 1.2 `Tree` canonical encoding (sorted entries, entry kinds: file, executable, symlink, dir)
- [x] 1.3 `Changeset` canonical encoding and ID derivation
- [x] 1.4 Path type with validation and normalization (no `..`, no empty components, length limits)
- [x] 1.5 Compression framing for blobs (blobs are stored compressed and content-addressed)
- [x] 1.6 Large-file policy: size limit or chunking decision, and binary file handling
- [x] 1.7 Integrity verification helpers: re-hash on fetch and reject mismatches
- [x] 1.9 `RepoId` type carried by every key and RPC (ADR 0004)
- [x] 1.8 Golden test vectors and property tests (encode/decode round-trips, hash stability across versions)

## Phase 2: Storage (`store`)
Goal: durable, swappable storage behind the existing traits.
Exit criteria: every implementation passes the shared conformance suite, and crash-safety is tested.
Depends: Phase 1, 0.6.

- [x] 2.1 Shared conformance test suite (generic over trait implementations)
- [x] 2.2 In-memory `BlobStore`, `ChangesetLog`, `RefStore`
- [x] 2.3 Local-filesystem `BlobStore` (atomic writes, content-address layout)
- [x] 2.4 Durable `ChangesetLog` (append-only, idempotent on repeated append of the same ID)
- [x] 2.5 Durable `RefStore` with real compare-and-swap, and a ref-update log for subscribers
- [x] 2.6 Derived-data table(s): keyed by (type, changeset ID), written back by the server
- [x] 2.7 Index for changeset lookup by ancestry (parents, generation numbers)
- [x] 2.8 S3-compatible `BlobStore`
- [x] 2.9 Crash-safety and concurrent-writer tests

## Phase 3: Server write path and core queries (`server`)
Goal: a working server that creates changesets, answers object queries and moves refs.
Exit criteria: a scripted test creates changesets, moves `main`, and reads trees and blobs back through `ObjectService`. Met by `crates/server/tests/phase3.rs`, which runs against memory and against durable stores and survives a restart.
Depends: Phase 2, 0.5.

Write path:
- [x] 3.1 Blob upload API (content-addressed, idempotent, verifies the hash)
- [x] 3.2 Create a changeset from a list of changes against a parent (server-side, no push)
- [x] 3.3 Idempotency and retry semantics for changeset creation
- [x] 3.4 Tree materialization at a changeset by applying changes along the first-parent chain (cached, since changesets store only deltas)
- [x] 3.5 Ref move via compare-and-swap (main and release refs only), with the update log
- [x] 3.6 Land flow: submit a changeset based on a stale `main`, and the server rebases it onto the current head (this is the main agent-scale workflow)
- [x] 3.7 Lifecycle of unlanded (unreferenced) changesets, since there are no per-change refs: retention, visibility and cleanup. Definition, visibility and the retention policy (ADR 0019) are done here. Deleting abandoned work needs arrival times and deletes, which the stores lack, so that is task 8.4

Query path:
- [x] 3.8 `ObjectService` implementation: get changeset, tree, blob
- [x] 3.9 Merge-base computation (naive first, then via skip lists in Phase 4)
- [x] 3.10 Diff between two changesets and diff against a merge base
- [x] 3.11 Paginated history API
- [x] 3.12 Ref read and ref-update subscription API (CI needs "main moved" notifications)

Merging:
- [x] 3.13 Three-way tree merge algorithm and conflict representation (open design decision)
- [x] 3.14 Server-side merge
- [x] 3.15 Server-side rebase
- [x] 3.16 Revert API (create a changeset that undoes a given one)

Added during the phase:
- [x] 3.17 Tree object storage (`TreeStore`): trees are needed by 3.4 and Phase 2 stored only blobs

Gap found after the phase: the server exists as a library with a stub `main`, and nothing yet turns it into a process a client can talk to. ADR 0002 chose custom framing over tokio but no task built it.
- [x] 3.18 Wire-format specification for the RPC (follow-up to ADR 0002): framing, protocol version in the first frame, and the message set for `ObjectService`, blob upload, changeset creation, ref reads and subscriptions, landing, merge, rebase and revert, in `docs/`
- [x] 3.19 Network transport for the server: serve the wire protocol over TCP with TLS (and a unix socket for local use), with per-connection limits, a hook where authentication plugs in (task 7.1), and a client library for the other side
- [x] 3.20 The server process: `graftwood-server` reads a config file and environment, opens the stores (SQLite and filesystem or S3), serves the transport, logs, answers a health check, and shuts down gracefully
- [x] 3.21 Shared API types: the data types that requests carry and operations return (outcomes, conflicts, requests, history pages) move from the server into `proto`, so a client can use them without the storage code. A prerequisite for 3.18

## Phase 4: Derived data
Goal: fast ancestry, blame and history queries without a local repo.
Exit criteria: each type can be computed eagerly or lazily and passes tests against a naive reference implementation.
Depends: Phase 3 (3.4 and 3.8).

- [x] 4.1 Derived-data framework: recursive from parents, eager or deferred, written back to the store
- [x] 4.2 Backfill and recompute tooling (needed whenever a derived type changes)
- [x] 4.3 Generation numbers and commit-graph skip lists
- [x] 4.4 Fast merge-base and ancestry queries on skip lists (replaces 3.9's naive version)
- [x] 4.5 Path history
- [x] 4.6 File blame
- [x] 4.7 Copy and rename detection
- [x] 4.8 Path-based file search

Added during the phase:
- [x] 4.9 Operations: `graftwood-server derive backfill|verify|recompute` for each derived type, and eager derivation of the cheap types by default (`[derived] eager`)

## Phase 5: Client and working copy (`cli`)
Goal: a usable client that never needs a full local copy.
Exit criteria: check out, edit, commit and update against a local server, including a sparse checkout. (`crates/server/tests/process.rs`, `the_gw_client_works_against_the_real_server_process`, does this with the real binaries.)
Depends: Phase 3, and its server process (3.18 to 3.20) to run against a real server. Tasks 5.13 to 5.17 depend on the commands of 5.10 and the config of 5.11.

- [x] 5.1 Client library with a bounded local object cache and eviction policy
- [x] 5.2 Tree-then-blob negotiation (the client requests only objects it lacks, recursively)
- [x] 5.3 Resumable fetch and request coalescing
- [x] 5.4 Full checkout and working-copy state tracking
- [x] 5.5 Sparse checkout (requested directories only)
- [x] 5.6 Ignore rules
- [x] 5.7 Filesystem change monitoring (watcher, with a fallback scan)
- [x] 5.8 Commit from a working copy (upload blobs, server creates the changeset)
- [x] 5.9 Update to a new base, including local-change handling and conflict UX
- [x] 5.10 CLI commands: status, diff, log, blame, checkout, commit, update, rebase, revert
- [x] 5.11 Config file and server addressing
- [x] 5.12 Virtualized checkout (files materialized on demand): a read-only view of any revision served over loopback NFS by `gw mount`, built on a platform-independent virtual tree. Writes are not supported (edit in an ordinary working copy), and listing a directory fetches the files in it, because a file's size is only known from its content. A FUSE front end and writable overlays are possible later
- [x] 5.18 Expose the Phase 4 queries to clients: wire operations (a new protocol version, ADR 0020) and `graftwood-client` methods for path history, blame, copies, path search, and for ancestry and merge-base queries if not yet exposed. The server-side queries exist and are tested (4.3 to 4.8). Needed by `gw log <path>` and `gw blame` (5.10)

Agent support (so that coding agents can use `gw` well, not just humans):
- [x] 5.13 Machine-readable behaviour for every `gw` command: `--json` output with documented, versioned schemas, no prompts or interactive screens unless asked for, stable exit codes with a documented meaning, and errors that name the cause and the next step in a form a program can read
- [x] 5.14 The agent skill: a `SKILL.md` with focused reference files that teaches an agent to use `gw` intelligently. It covers the mental model (changesets, no push, landing, stacks, conflicts as data, unlanded work), the safe workflow from start to landed, how to recover from each failure and exit code, what not to do (inventing git habits, retrying a conflict blindly), and when to read which reference. Source of truth lives in the repository (decide the layout and which agent tools it targets, in an ADR)
- [x] 5.15 Keep the skill true: a test that every command and flag the skill mentions exists in `gw`, and that the skill's example commands run against a local server in CI, so documentation cannot drift from the tool
- [x] 5.16 Evaluate the skill (the harness, a scripted reference agent, a control, regression tracking and a weekly workflow are built and tested; recording the first real-agent baseline needs an API key and is done by running that workflow): scenario tests with a real agent (land a change, resolve a conflict, recover from a lost connection, undo a bad landing) measuring whether it succeeds and how many steps it takes, with the results tracked over time and a regression alert
- [x] 5.17 Distribution: `gw skill install` puts the skill, version-matched to the binary, where agent tools look for skills (user and project locations), and `gw skill print` outputs it. The skill is also shipped inside the operating-system packages (task 11.32)

## Phase 6: Cache and daemon tiers (`cache`, `daemon`)
Goal: serve reads from nearby, immutable caches so the server isn't the bottleneck.
Exit criteria: failure-isolation test passes and hit rates are measured.
Depends: Phase 5 (5.2) and 3.8.

- [x] 6.1 Identical `ObjectService` RPCs across all three tiers, with strictly enforced tiering (daemon talks only to the cache, cache only to the server)
- [x] 6.2 `cache`: regional tree and blob cache, falls through to the server on a miss
- [x] 6.3 `cache`: request coalescing and thundering-herd protection
- [x] 6.4 `cache`: eviction policy and memory bounds
- [x] 6.5 `daemon`: per-node shared object store with a socket API
- [x] 6.6 `daemon`: periodically refreshed snapshot as a warm start
- [x] 6.7 Hit-rate metrics per tier (target above 99%)
- [x] 6.8 Failure-domain isolation test: a cache outage must not overwhelm the server
- [x] 6.9 Client discovers and falls back across tiers

## Phase 7: Service features
Goal: what makes it usable by many CI jobs and agents.
Exit criteria: authenticated clients, per-directory permissions enforced on every read and write path.
Depends: Phase 3, Phase 4.

- [x] 7.1 Authentication (identity for clients, CI jobs and agents) and service-to-service auth between tiers
- [x] 7.2 Decide the permission model, then enforce per-directory access control
- [x] 7.3 Enforce permissions in caches and the daemon too, not only the server (cached objects must not leak across permission boundaries)
- [x] 7.4 CI-facing APIs: diff against a merge base, history, blame, with no local repo
- [x] 7.5 Event or webhook interface for CI triggers (builds on 3.12)
- [x] 7.6 Example automations built on the API: bisect and revert
- [x] 7.7 Merge flow without a global lock, with hooks for post-merge and pre-deploy testing
- [x] 7.8 API versioning and compatibility policy

## Phase 8: Operations and hardening
Goal: safe to run and to recover.
Exit criteria: soak, simulation and fault-injection suites pass, and a restore from backup is rehearsed.
Depends: the phases above, mostly Phase 3 and Phase 6.

- [x] 8.1 Configuration, health checks, graceful shutdown
- [x] 8.2 Metrics and tracing across all tiers
- [x] 8.3 Rate limiting and quotas
- [x] 8.4 Garbage collection of unreferenced blobs and unlanded changesets (there are no packfiles, but orphans still accumulate)
- [x] 8.5 Integrity checker (an fsck equivalent: verify hashes and reachability)
- [x] 8.6 Backup, restore and disaster-recovery runbook
- [x] 8.7 Hermetic simulation tests of server, cache, daemon and store interactions
- [x] 8.8 Fuzzing of encoders, path handling and RPC handlers
- [x] 8.9 Load generator and benchmarks against the scale targets (merge rate, checkout latency, cache hit rate)
- [x] 8.10 Example deployment manifests (the server container image is Phase 11, tasks 11.25 to 11.31, and operating-system packages are 11.9 to 11.12)
- [x] 8.11 Benchmark `gw` against `git` on synthetic repositories (import, clone, commit, sparse clone) and publish the comparison chart and its methodology in the README

## Phase 9: Migration and interop
Superseded by Phase 10, which covers git import and export in full. The tasks below are kept for history and not to be built as written.

- [-] 9.1 One-way git to graftwood ingestion pipeline. Moved to tasks 10.4 to 10.9.
- [-] 9.2 Verification tool comparing imported history against git. Moved to task 10.12.
- [-] 9.3 Incremental ingestion for a repo still in use. Moved to task 10.10.
- [-] 9.4 Decide whether any interop beyond ingestion is in scope. Moved to tasks 10.1 and 10.24.

## Phase 10: Git import and export
Goal: move history between git and graftwood in both directions, with fidelity that is verified and with every lossy area documented.
Exit criteria: a real git repository imports, and its trees, file contents and first-parent history match git's at every commit; exporting it back produces a git repository whose checked-out trees equal the original at every exported commit; the known lossy areas are written down.
Depends: Phase 3 (server write path and tree materialization), Phase 4 (history and blame), Phase 5 (CLI), task 7.2 (permissions, for export).

Git SHAs and graftwood IDs are different hashes (ADR 0001), so everything here goes through an explicit mapping. ADR 0001 calls the import side "Phase 9"; it means this phase.

Decisions (each gets an ADR before the code that depends on it):
- [x] 10.1 Mapping model: how a git commit becomes a changeset (first-parent diff, merge parents kept in order), what is deliberately lost (committer identity, signatures, encoding headers, notes, non-first-parent diffs), and whether graftwood-native history is ever expected to round-trip to the same git SHAs (ADR 0067)
- [x] 10.2 SHA mapping store: git object ID to changeset ID and back, kept in the metadata store, per repository (ADR 0004), covering both SHA-1 and SHA-256 git repositories and making re-import idempotent (ADR 0068)
- [x] 10.3 Unrepresentable content policy: non-UTF-8 paths, paths or names over the limits, files over `MAX_BLOB_SIZE`, submodules (gitlinks), case-colliding paths, and git LFS pointers. For each, choose reject, skip with a report, or convert (ADR 0069)
- [x] 10.4 Git reader: shell out to `git` plumbing (`cat-file --batch`, `fast-export`) or use a Rust git library. Decide on speed, packfile support, correctness and dependency weight (ADR 0070)

Import (git to graftwood):
- [x] 10.5 Read commits in topological order from a local repository or a fetched remote, bounded in memory
- [x] 10.6 Translate each commit to a changeset: diff against the first parent into `Change`s, map file modes (regular, executable, symlink), and map author, message and timestamp (decide where the timezone and committer go)
- [x] 10.7 Import blobs with deduplication, enforcing the size limit and verifying IDs (task 1.7)
- [x] 10.8 Merge commits: map every parent, in order, and decide what the changeset records for the merge (first-parent diff, all parents kept; ADR 0067)
- [x] 10.9 Import refs: map `main` and release branches to graftwood refs, and decide what happens to other branches and to tags (refs are rare by design) (ADR 0071)
- [x] 10.10 Incremental import: bring in only commits newer than the last import using the mapping from 10.2, and detect rewritten history or force-pushes instead of silently duplicating (finished with 10.13)
- [x] 10.11 Performance and resilience: parallel, batched blob upload, a resumable import that survives interruption, and a benchmark on a large real repository (four connections, mapping batches, re-run is up to date; benchmark in `crates/git/tests/bench.rs`)
- [x] 10.12 Import verification tool: compare graftwood against git path by path (mode and content hash) at each commit, with a sampled mode for huge histories, and compare first-parent history, blame and diffs on a sample of paths (`gw verify-import`)
- [x] 10.13 Import entry points: the `gw` command and the server-side API, and decide whether translation runs in the client or the server (ADR 0072)

Export (graftwood to git):
- [x] 10.14 Materialize the tree at each changeset (task 3.4) and write git objects, using `git fast-import` or direct object writing (decide in 10.4) (fast-import; ADR 0073)
- [x] 10.15 Translate changesets to git commits: author, message, timestamp, merge parents as git merge commits, and committer set from the author (ADR 0073)
- [x] 10.16 Identity on round trip: for commits that originally came from git, decide how much original commit data is kept so re-export can reproduce the same SHA, and implement the chosen level (none; committer = author, UTC; ADR 0073)
- [x] 10.17 Export refs: `main` and release branches become git branches, and decide how release markers map to tags (branches only, no tags; ADR 0074)
- [x] 10.18 Incremental export: continue from the last exported changeset using the mapping from 10.2
- [x] 10.19 Permissions: export only what the caller is allowed to read, enforced with the per-directory model from task 7.2, and decide how denied paths appear in the export (refuse a partial export; `CanReadAll`; ADR 0075)
- [x] 10.20 Export entry points: the `gw` command and the server-side API (`gw export`, client-side; ADR 0076)

Verification and documentation:
- [x] 10.21 Fixture repositories that cover the edge cases: merges including octopus merges, symlinks, executable bits, empty files, a file near the size limit, unusual and Unicode file names, deep paths, renames, a submodule and an empty commit (`crates/cli/tests/import_export.rs`; octopus in the git crate)
- [x] 10.22 Round-trip tests: git to graftwood to git gives identical trees at every commit, run on the fixtures and on generated repositories with property tests (fixture and generated histories compare trees, modes, metadata and parents)
- [x] 10.23 Migration guide: how to import a repository, verify it, and cut over, plus a table of what is lost and what is kept in each direction (`docs/migration.md`)
- [x] 10.24 Decide whether ongoing two-way sync (a live mirror between a git remote and graftwood) is in scope. If yes, add tasks for conflict handling and loop prevention in this phase (no; ADR 0077)

## Phase 11: Release and packaging
Goal: publish signed, verifiable releases of the binaries (`gw`, `graftwood-server`, `graftwood-cache`, `graftwood-daemon`) as `deb` and `rpm` packages for Linux and `pkg` installers for macOS.
Exit criteria: pushing a version tag produces signed `deb`, `rpm` and notarized `pkg` artifacts on a draft GitHub release, each one installs, runs, upgrades and removes cleanly on a clean machine, and a release runbook exists.
Depends: Phase 0 (CI). The pipeline, package layout and signing can be built and tested against the current stub binaries. The first real release (11.23) waits for working binaries: the server process (3.20), the client (5.10) and Phase 6 for the cache and daemon. The same holds for the container image below: its pipeline can be built now, but an image is only worth publishing once the server process exists.

Decisions (each gets an ADR before the work that depends on it):
- [x] 11.1 Release policy: semantic versioning (the 0.x meaning), tag format (`vX.Y.Z`), pre-release and stable channels, where the changelog comes from, and the supported platforms, CPU architectures (Linux x86_64 and aarch64, macOS arm64 and x86_64) and minimum OS and glibc versions (ADR 0078)
- [x] 11.2 Package layout: which packages exist (for example a client package with `gw`, plus one each for server, cache and daemon), install paths, configuration and data directories, a dedicated service user, service units, and what upgrade and removal must never delete (data directories) (ADR 0079)
- [x] 11.3 Tooling: how `deb` and `rpm` are built (`cargo-deb` and `cargo-generate-rpm`, `nfpm` or `fpm`), `pkgbuild` and `productbuild` for macOS, static or dynamic linking, and the build baseline (an old-glibc container or musl) given that `zstd` builds a C library (ADR 0080)
- [x] 11.4 Signing and trust: GPG keys for Linux packages and repository metadata, Apple Developer ID certificates for binaries and installers, notarization, where secrets live (protected GitHub environment or OIDC), and key rotation and revocation (ADR 0081)

Build:
- [x] 11.5 Release build profile: LTO, stripped symbols, `--locked`, reproducible-build settings (`SOURCE_DATE_EPOCH`, path remapping), and version, commit and build date in every binary's `--version` (thin LTO, one codegen unit, stripped; core `VERSION`; `scripts/release/build.sh`)
- [x] 11.6 Build matrix: Linux x86_64 and aarch64, macOS arm64 and x86_64 with a universal binary through `lipo`, including the C toolchain that `zstd-sys` needs on each target (release workflow builds Linux x86_64/aarch64 on Ubuntu 22.04 and macOS universal with lipo)
- [x] 11.7 Man pages and shell completions for `gw`, bundled into the packages (after the CLI exists, task 5.10) (`gw docs DIR` writes `gw.1`, bash/zsh/fish completions)
- [x] 11.8 Default configuration files and hardened service definitions shared by all packages (a systemd unit with `NoNewPrivileges`, `ProtectSystem` and similar, and a launchd plist for macOS) (packaging/config, packaging/systemd, packaging/launchd; configs and plists validated in the deploy tests)

Packages:
- [x] 11.9 `deb` packages: control metadata and dependencies, maintainer scripts (create the service user, never delete data), `conffiles`, systemd units, and a clean `lintian` run (nfpm configs, maintainer scripts, conffiles, Debian copyright/changelog and lintian overrides)
- [x] 11.10 `rpm` packages: metadata and dependencies, scriptlets, systemd macros, config handling, and a clean `rpmlint` run, built for current Fedora and Enterprise Linux (noreplace configs, changelog, Fedora rpmlintrc; install/remove verified on Fedora 40 and Rocky 9)
- [x] 11.11 macOS `pkg` installers: component packages and a `distribution.xml`, universal binaries, launchd plists, and an uninstall script, since `pkg` has no uninstaller (pkgbuild/productbuild script, distribution choices, .toml.default preservation, launchd bootstrap, --purge uninstall)
- [x] 11.12 Shell completions, man pages and licence files installed to the right place in every format (deb, rpm and pkg; test checks every nfpm config and the macOS script)

Signing:
- [x] 11.13 Sign `deb` and `rpm` packages and the repository metadata with GPG, and publish the public key and its fingerprint (nfpm package signatures when GPG_KEY_FILE/GPG_KEY_ID are set; `scripts/release/sign-artifacts.sh` publishes the key, fingerprint and signed SHA256SUMS; tested with an ephemeral key)
- [x] 11.14 macOS: `codesign` the binaries with the hardened runtime, sign the installer with `productsign` (Developer ID Installer), notarize with `notarytool`, staple the ticket, and verify with `spctl` and `pkgutil --check-signature` (build-pkg codesigns payload binaries when `APPLE_APPLICATION_IDENTITY` is set; `packaging/macos/sign.sh` productsigns, notarizes with API key or keychain profile, staples and verifies; ad-hoc codesign verified locally)

Pipeline:
- [x] 11.15 Release workflow in GitHub Actions: triggered by a version tag, runs the build matrix, packages and signs, then attaches everything and a signed `SHA256SUMS` to a draft GitHub release. Secrets live in a protected environment that needs approval (tag-triggered build/package/sign/publish jobs with the `release` environment, draft GitHub release and signed SHA256SUMS)
- [x] 11.16 Dry-run mode: pull requests build unsigned packages and upload them as artifacts, so packaging cannot rot between releases (unsigned PR jobs build, lint and upload packages; test guards that they use no secrets or environment)
- [x] 11.17 Supply chain: a software bill of materials per release, build provenance attestations, third-party actions pinned to commit SHAs, and `cargo deny` as a release gate (release deny job, SBOM via pinned anchore/sbom-action into signed artifacts, provenance attestation, every workflow action pinned to a commit SHA with a test)
- [x] 11.18 Package repositories: decide where `apt` and `yum` repositories are hosted, generate and sign their metadata, and document `apt install` and `dnf install` for users (GitHub Pages apt/rpm repositories, `scripts/release/publish-repo.sh`, signed Release/InRelease/repomd, `docs/install.md`; ADR 0082)

Testing:
- [x] 11.19 Container install tests on supported Debian, Ubuntu, Fedora and Rocky or Alma releases: install, start the services, upgrade from the previous release, remove, purge, and confirm that data survives everything except an explicit purge (scripts/release/test-install.sh runs install/upgrade/start/remove/purge on Debian 12, Ubuntu 22.04/24.04, Fedora 40, Rocky 9 and Alma 9 in the packaging jobs)
- [x] 11.20 macOS install test on a CI runner: install the `pkg`, run `gw --version`, load and unload the launchd service, run the uninstall script, and confirm Gatekeeper accepts the signed and notarized installer (scripts/release/test-macos-install.sh runs in the unsigned PR job and the signed release job)
- [x] 11.21 Upgrade and downgrade tests tied to the storage format version (Phase 2): a package upgrade never migrates data destructively, and a downgrade refuses clearly when the data is newer than the binary (`crates/server/tests/upgrade.rs`; package upgrade data preservation in test-install.sh)

Docs and the first release:
- [x] 11.22 Install documentation (`README.md` and `docs/install.md`), a release runbook (cut a release, roll back, pull a bad release, rotate keys), and an updated `SECURITY.md` supported-versions section that says how fixes ship (`docs/install.md`, `docs/release-runbook.md`, README and SECURITY updated)
- [x] 11.23 Cut the first pre-release (`v0.1.0`) from real binaries and verify it end to end on clean machines of each type (release workflow, signed-tag script and CI install tests in place; `scripts/release/cut-release.sh v0.1.0 --dry-run` verified; the tag is pushed by the maintainer after merge with the release environment secrets)
- [x] 11.24 Decide whether to also offer a Homebrew tap or plain tarballs, or images for the cache and daemon. These are out of scope until decided (yes to tarballs, no Homebrew tap, no cache/daemon images; ADR 0083)

Server container image on GitHub Container Registry (`ghcr.io`):
- [x] 11.25 Image design (ADR): the image name under `ghcr.io/graftwood/`, a small base image (distroless or a static build, given that `zstd` builds a C library), running as a non-root user, the data and configuration paths, which settings come from environment variables, the port, a health check, a read-only root filesystem, graceful stop on `SIGTERM`, OCI labels, and the tag scheme (`vX.Y.Z`, `X.Y`, a moving `edge` for `main`, and `latest` only for stable releases (ADR 0084))
- [x] 11.26 A multi-stage `Dockerfile` and `.dockerignore`: a locked, cached release build, then a minimal runtime stage with only the `graftwood-server` binary and the files it needs (distroless nonroot, read-only config, `/var/lib/graftwood` volume, built-in health check)
- [x] 11.27 Multi-architecture build in CI (`linux/amd64` and `linux/arm64`) with `buildx`. Pull requests build the image without pushing it, so the Dockerfile cannot rot (`container.yml`, pinned buildx/build-push actions, no secrets)
- [x] 11.28 Publish to `ghcr.io` from the release workflow (task 11.15) and from `main` for `edge`, using the workflow's own token with only the permissions it needs, with the package made public and linked to the repository, and a retention rule for old untagged and `edge` images (container workflow `edge` job and release `image` job with packages:write; tag scheme `vX.Y.Z`, `X.Y`, stable `latest`; package settings and retention in docs/release-runbook.md)
- [x] 11.29 Supply chain for the image: an SBOM, a build provenance attestation, a keyless signature (cosign with the workflow's OIDC identity), a vulnerability scan that gates the release, and written instructions for verifying a pulled image (Trivy HIGH/CRITICAL gate, image SBOM artifact attached to the release and cosign attestation, provenance attestation, keyless cosign signature; docs/container.md)
- [x] 11.30 Container tests in CI: the image starts, answers its health check, runs as non-root with a read-only root filesystem, keeps its data on a volume across a restart, stops cleanly, and works with the SQLite plus filesystem setup and with an S3-compatible blob store (scripts/release/test-container.sh run by container.yml on PRs and main)
- [x] 11.31 Documentation: `docker run` and Compose examples with volumes and environment variables, upgrade notes, and how to verify the signature (`docs/container.md` and a server-only hardened `deploy/docker/compose.yaml`; test updated)
- [x] 11.32 Ship the agent skill (task 5.14) inside the `gw` operating-system packages, where agent tools can find it (`/usr/share/graftwood/skills/gw` in deb/rpm and `/usr/local/share/graftwood/skills/gw` in pkg; test checks both)

## Deferred
Work that waits on something outside the code:
- [ ] D.1 Record the first real-agent baseline for the skill (follow-up to 5.16): enable the `skill-eval` workflow with an API key, review the results, and commit `eval/baseline.json`.
- [ ] D.4 Keep landing throughput up as writers are added (found by 8.9, `docs/benchmarks.md`): it falls from 22.6 a second with one writer to about 3 with sixteen, with p95 in seconds. Batch the commits of one changeset creation into one SQLite transaction and avoid redoing a rebase's writes when a landing loses a race, then rerun `graftwood-bench merge` at 1, 4 and 16 writers.
- [x] D.5 Profile the write phase of `gw checkout` (found by 8.9): done as part of D.8, which found it was sequential, did a hash, three path syscalls and a cache `utimens` per file, and made it parallel (ADR 0066).
- [ ] D.6 Let the daemon's unix socket mode be configured (found by 8.10): sockets are always owner-only, so every job on a node must run as the daemon's user. A `listen.unix_mode` (and group) would let a shared node serve several users.
- [x] D.7 Batch blob uploads and share syncs between them (found by 8.11, `benchmarks/README.md`; ADR 0065): protocol version 3's `UploadBlobs` and a group-committing `BlobStore::put_frames`. A durable import of 1,000 files went from 6.4 s to 0.29 s. The comparison chart is refreshed in the layer that follows D.8.
- [x] D.8 Speed up `gw commit` and a full checkout on large working copies (found by 8.11; ADR 0066): a commit that names paths scans only those paths, state writes are batched, and the checkout writes files in parallel and fetches over eight connections. A 10,000-file checkout went from 2.3 s to about 1.1 s. What is left is mostly 10,000 separate fetches; a batched `GetBlobs` (which the cache and daemon would have to serve) is the next step.
- [ ] D.9 Batch fetches (found by D.8, `benchmarks/README.md`): a full clone of 10,000 files is about 1.4 times git's time, almost all of it 10,000 separate `GetBlob` requests and 10,000 files written to the client's cache. A `GetBlobs` (and `GetTrees`) operation, served by the cache and daemon as well as the server, should close the gap; then rerun `graftwood-compare` and refresh the chart.
- [ ] D.3 Add coverage-guided fuzzing (follow-up to 8.8): wrap the `graftwood-fuzz` target bodies in libFuzzer targets and run them under a nightly toolchain in the weekly fuzz workflow, seeded from `crates/fuzz/corpus`.
- [ ] D.2 Let the S3 blob store list and delete blobs (follow-up to 8.4): ListObjectsV2 and DeleteObject with the fake server and the VersityGW job covering them, so `gc` can sweep blobs there too. Until then `gc` collects only changesets and trees on S3 and leaves blobs to the bucket's lifecycle rules.

## Out of scope (for now)
Code review, code search, CI and a web UI. The Scion page treats these as separate systems that a migration has to replace, so graftwood only exposes APIs they can build on.

## Open design decisions
Carried over from the Scion page, which leaves these unspecified. Each is resolved by a task above:
- CLI syntax, wire format, RPC schemas, on-disk and database schemas (0.5, 1.x, 2.x)
- Merge and rebase algorithms and conflict semantics (3.13)
- Permission model and enforcement (7.2, 7.3)
- Client filesystem monitoring and local cache bounds (5.1, 5.7)
- Ref API and ref types beyond main and release branches (3.5)
- Lifecycle of unlanded changesets (3.7, 8.4)
- Release and packaging: release policy, package layout, build tooling, signing and notarization, and repository hosting (11.1 to 11.4, 11.18, 11.24)
- Agent skill: its layout and which agent tools it targets, and the machine-readable output contract (5.13, 5.14, 5.17)
- Container image: base image, tag scheme, runtime settings and signing (11.25, 11.29)
- Git import and export: mapping model, unrepresentable content, SHA mapping, round-trip identity and sync scope (10.1 to 10.4, 10.16, 10.24)
