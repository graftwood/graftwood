# Roadmap

The full sequence, with what each phase delivers, is in
[`docs/specs/graftwood-architecture.md`](docs/specs/graftwood-architecture.md#delivery-phases).
This page tracks where things stand.

## Done

- Workspace, lints, CI (format, clippy, build, test, per-file coverage,
  rustdoc, MSRV, supply chain), and a tag-and-release workflow.
- Draft specs: architecture, data model, and API.
- **Core data model** ([plan](docs/plans/graftwood-data-model.md)): object ids, paths, trees,
  changesets, the in-memory log and compare-and-swap refs, root-tree
  derivation by path copying; the server's object, changeset, and ref routes;
  `gw import`, `commit`, and `clone` (including one-directory clones); and an
  Graftwood backend in `graftwood-bench`.
- **Derived data and queries** ([plan](docs/plans/graftwood-derived-data.md)):
  generation numbers, first-parent skip lists, and lazy path history;
  `IsAncestor`, `MergeBase`, `Stat`, `ListTree`, `ReadFile`, `Diff`, and `Log`
  by range and by path, in memory; their server routes; and `gw log` and
  `gw diff`.
- **Server-side rebase and landing** ([spec](docs/specs/graftwood-rebase-landing.md),
  [plan](docs/plans/graftwood-rebase-landing.md)): `Rebase` and `Revert` with
  file-level conflicts reported all at once, `Land` with its retry loop over the
  ref swap, in memory; their server routes and the `MergeConflict` error; `gw
  rebase`, `land`, and `revert`; and `gw commit`, which lands and takes in what
  other writers changed instead of failing on a lost race.

- **Persistent stores** ([spec](docs/specs/graftwood-persistence.md),
  [plan](docs/plans/graftwood-persistence.md)): a filesystem `ObjectStore` and a
  SQLite `MetadataStore` behind the engine's two storage ports, in the new
  `graftwood-store` crate; a write order (objects, then the log, then refs,
  durable before memory) that a failure at any durable step cannot break,
  tested by failing every one; `graftwood-server --data-dir`, which survives a
  restart and a `SIGKILL`; and a benchmark column that shows what durability
  costs.

- **The client and the node daemon** ([spec](docs/specs/graftwood-client-daemon.md),
  [plan](docs/plans/graftwood-client-daemon.md)): `gw status` and `gw update`;
  `graftwood-daemon`, one per machine, on a private Unix socket, in front of the
  server with a bound on what it sends upstream; a filesystem watcher and change
  journal in it, so `status` and `commit` look only at the paths that changed, with
  an answer proved equal to a full scan's; a node-local object store, bounded as two
  generations, that fetches each object from the server once however many working
  copies ask; and booting a new daemon from a snapshot. **One finding:** on macOS
  the journal's freshness check costs about 11 ms (FSEvents' delivery latency), so a
  watched `status` only beats a walk above roughly 11,000 files there, while on
  Linux it wins at every size (10,000 files: 2.0 ms against an 11.4 ms walk); the
  numbers are in
  [`benchmarks/README.md`](benchmarks/README.md#the-change-journal), and `gw` now
  scans working copies of fewer than 8,000 files on macOS (`--journal-min-files`).

- **Git ingestion** ([spec](docs/specs/graftwood-git-ingestion.md),
  [plan](docs/plans/graftwood-git-ingestion.md)): `gw git import` reads a git
  branch's first-parent history through the `git` binary and creates one changeset
  per commit, with `git.*` provenance metadata, resuming after the last commit it
  imported, and counting everything git holds that Graftwood cannot (submodules,
  invalid paths, oversized files) instead of dropping it. **Two findings:** a
  repository holds one root changeset, so an import needs an empty repository; and
  an import is slower than git's export (about 0.5 ms a commit in memory, and
  durable 1 to 2 ms a commit on Linux but 11 to 12 ms on a laptop where a flush is
  slow, because each changeset names the one before it and is flushed), with the
  lever, a server operation that creates a run of changesets as one group,
  described in [`benchmarks/GIT.md`](benchmarks/GIT.md#importing-git-history).

- **Git export** ([spec](docs/specs/graftwood-git-export.md),
  [plan](docs/plans/graftwood-git-export.md)): `gw git export` writes a ref's
  first-parent history into a git repository as one commit per changeset, through
  `git fast-import`, with commit ids that are a pure function of the changeset
  (so a linear history imported and exported into an empty repository gets its
  original ids, and exporting into the source reuses every original commit), a
  changeset-to-commit map in `refs/notes/graftwood`, and a branch that only moves
  forward. **One finding:** an empty commit has no changeset, so the commit after
  it is rebuilt rather than reused. An export costs about twice a plain
  `fast-import` of the same commits, and durability adds nothing because export
  only reads; numbers in
  [`benchmarks/GIT.md`](benchmarks/GIT.md#exporting-to-git).

- **Agent skill** ([spec](docs/specs/graftwood-agent-skill.md),
  [plan](docs/plans/graftwood-agent-skill.md)): `skills/graftwood/` teaches a coding
  agent the `gw` working loop, how to recover when a commit or update is refused, and
  `gw git`, shipped in the binary (`gw skill print`, `gw skill install`) and
  installable with `npx skills add graftwood/graftwood --skill graftwood`. Tests
  parse every command it shows, perform every recovery it describes, and match every
  output line it quotes. **Findings:** the two commonest refusals (`UpdateConflict`,
  `CommitConflict`) both end in a fresh clone with the edit reapplied by hand, because
  conflicts are per path and `gw` cannot drop one path's local change; and the
  repository's own contributor skill is found by the installer too. All six evaluation
  tasks passed with and without the skill on one run each, so they do not yet show
  that it helps, only that it does not mislead
  ([`evals/agent-skill/`](evals/agent-skill/README.md)).

- **Packages** ([spec](docs/specs/graftwood-packaging.md),
  [plan](docs/plans/graftwood-packaging.md)): `.deb` and `.rpm` (two each, so a laptop
  gets no server), `.dmg`, and tarballs, glibc and static musl, built from the tag on native
  runners with reproducible tarballs, license notices, checksums and attestations, each
  installed and used on a clean system before it ships, and the release gated on them.
  The install guide is [`docs/install.md`](docs/install.md). **Findings:** the musl
  builds work first time; the static stack is slower (a durable import 3 times, a lone
  commit 2.7 times on one arm64 run); and the first release, v0.2.2, made all
  fifteen files, verified attestations, and installable downloads. The release workflow no
  longer publishes to crates.io; distribution through Homebrew, apt, yum, and paru comes later.

- **Network tiers** ([specs](docs/specs/graftwood-network-tiers.md),
  [plan](docs/plans/graftwood-network-tiers.md)): `https://` in `gw` and the daemon with
  certificate checks and no way to turn them off, and a refusal of plain `http://` off the
  machine; a regional `graftwood-cache`, which answers only object reads, verifies every
  object, and shares one fetch among concurrent requests (eight daemons behind one cache
  cost the server one fetch); load shedding in the server with `Unavailable.processed`, so
  a write is retried only when nothing ran; Unix-socket listeners with a peer-user check,
  and a refusal of remote clients unless asked; the daemon's `--cache`; `gw remote` and one
  upstream, recorded by `gw clone`; and the tree-safety rules. **Finding:** with the server
  on the same machine the cache is slower (109 ms against 89 ms for a clone of 2,000
  files), as it must be; its value is a farther link, which the harness cannot show. Released as v0.2.3.

- **Scale hardening** ([spec](docs/specs/graftwood-scale-hardening.md),
  [plan](docs/plans/graftwood-scale-hardening.md)): `ListRefs` (which did not exist) in pages with
  `--max-ref-page`, protocol 1.5; the API says refs are independent and a changeset is how to get
  one answer; a deterministic simulation of concurrent writers with injected failures, checking six
  invariants over fixed seeds in the contract run (2,000 seeds also pass in the release profile);
  and `CommitSize`, the bytes a commit sends. **Findings:** the engine already holds every ref in
  name order, so paging needed no store change; a 1.5 client no longer binds a 1.4 server because
  the bind rule is per version, not per operation; and Graftwood sends about 1.25 times git's
  bytes for the largest commits, because nothing is compressed on the wire, while both follow the
  size of the change. Released as v0.2.4.

- **Restore** ([spec](docs/specs/graftwood-restore.md),
  [plan](docs/plans/graftwood-restore.md)): `gw restore PATH...` drops the local change to
  named paths (a changed or deleted file is written back from its base, a file added locally
  is removed), checking every path and fetching every blob before it writes anything. The
  agent skill teaches it, and its `UpdateConflict` recovery is now four steps in place instead
  of a fresh clone, performed by a test.

- **JSON output** ([spec](docs/specs/graftwood-json-output.md),
  [plan](docs/plans/graftwood-json-output.md)): `gw --json` prints one JSON line for `status`,
  `commit`, `update`, `clone`, `restore`, `log`, and `diff`, and on failure one JSON object on
  standard error whose `code` is the name the skill teaches and which lists the conflicting paths.
  A second round added `version`, `server-info`, `import`, `remote`, `land`, `rebase`, and
  `revert`; only `gw git` and `gw skill` refuse it, with `JsonUnsupported`. The text output is
  unchanged.

- **Chain creation** ([spec](docs/specs/graftwood-chain-creation.md),
  [plan](docs/plans/graftwood-chain-creation.md)): `CreateChain` (protocol 1.6) creates a run of
  changesets, each the child of the one before, in one request and one durable flush, and `gw git
  import` uses it. **Finding:** the durable import of 1,000 commits fell from 11.2 s to 0.42 s on
  the laptop (14 times at 10,000 commits, 117.6 s to 8.1 s), and `Repository::group` had to become
  re-entrant, since the server's own write group already surrounds every write.

- **Importing on from an export** ([ingestion spec](docs/specs/graftwood-git-ingestion.md#continuing-from-an-export),
  [plan](docs/plans/graftwood-git-continue.md)): a ref whose tip is a native changeset that was
  exported with `gw git export` can take the git commits made since: `gw git import` finds the
  newest commit whose note names the tip and continues after it, with the new changesets on top of
  the tip. A ref that moved on after the export, or a branch never exported from it, is still
  `NotAnImportRef`; grafting a git history under a native root is not supported.

Phases 12 to 15 (restore, JSON output, chain creation) shipped in v0.2.5: its checksums match, an
attestation verifies, `graftwood-cache` is in the server package, and the shipped `gw` reports
protocol 1.6 and prints `gw --json version`.

- **Distribution recipes** ([spec](docs/specs/graftwood-distribution.md),
  [plan](docs/plans/graftwood-distribution.md)): `render-distribution.sh` turns a release's
  `SHA256SUMS` into a Homebrew formula and an Arch `PKGBUILD`, tested against a real release's
  sums, and [`docs/distribution.md`](docs/distribution.md) says how to publish them and apt and
  yum repositories. **Nothing is published:** that needs a tap, an AUR account, and a signing key.

- **Agent context** ([spec](docs/specs/graftwood-agent-context.md),
  [plan](docs/plans/graftwood-agent-context.md)): a commit can say which agent, model, session and task
  wrote it. `gw commit --meta agent.KEY=VALUE` and `GRAFTWOOD_AGENT_NAME`, `_MODEL`, `_SESSION`, and
  `_TASK` record `agent.*` metadata (opt-in; a value is a short identifier, never prompt text; only the
  `agent.` family is accepted), it survives a rebase, and `gw show` reads it back. The skill teaches it.

Agent context and the hardening pass (the failed-landing simulation test, the benchmark re-check,
the tier docs, and CI jobs that run in parallel) shipped in v0.2.7: its checksums match, an
attestation verifies, and the shipped binaries record `agent.*` context from the environment and
`--meta` and print it with `gw --json show`. Phases 16 and 17 shipped in v0.2.6, and the distribution recipes render against its real
`SHA256SUMS`.

- **Blame** ([spec](docs/specs/graftwood-blame.md), [plan](docs/plans/graftwood-blame.md)): `Blame`
  (protocol 1.7) names, for each line of a file at a changeset, the changeset that last wrote it, as runs of
  lines, from the first-parent history of the path on the server; `gw blame PATH [--ref REF]` prints a line
  each, and `gw --json blame` carries each changeset's author and metadata, so an agent's `agent.model`
  shows on the lines it wrote. Not built: following a rename, and caching.

Blame shipped in v0.2.8: its checksums match, an attestation verifies, the server `.deb` carries
`graftwood-cache`, and the shipped `graftwood-server` and `gw` answer `gw blame` with each line's
changeset and author.

- **Text merge** ([spec](docs/specs/graftwood-text-merge.md), [plan](docs/plans/graftwood-text-merge.md)): a
  text file that both sides changed merges by line in `Rebase`, `Revert`, and `Land` when the edits do
  not touch (adjacent, overlapping, and same-point edits still conflict, as do deletes against edits,
  binary files, and files over 4 MiB or 50,000 lines). The changeset records `merged: PATH,...`, and
  `gw show` prints it. No new request or error. The simulation gained editors that share one file and a
  seventh invariant, that no editor's last landed edit is lost.

Text merge shipped in v0.2.9: its checksums match, an attestation verifies, the server `.deb`s carry
`graftwood-cache`, and the shipped `graftwood-server` and `gw` merge two working copies' edits to
different lines of one file, with `gw show` printing `meta merged: f.txt`.

- **Access control** ([spec](docs/specs/graftwood-access-control.md), [plan](docs/plans/graftwood-access-control.md)): a server
  started with `--tokens-file` requires a bearer token on every request but the health check and the version, and
  each token (made with `graftwood-server tokens create`, kept only as a hash, expiring within a year, revoked within
  a second of `tokens revoke`) has `read`, `write`, and `land:PATTERN` scopes and an optional path limit for the
  changesets it creates. `403 PermissionDenied` and `401 Unauthenticated` are new, `GET /v1/whoami` is protocol 1.8,
  and the server records the principal on what it creates. `gw login`, `logout`, and `whoami` keep a token per origin in
  a `0600` file, `GRAFTWOOD_TOKEN` goes only to a server the user named, the daemon passes the client's credential on
  and holds none, and the cache takes a read token for its upstream. Not built: recording who landed, rate limits per
  token, and read rules below the repository.

Access control shipped in v0.2.10: its checksums match, an attestation verifies, the server `.deb`s carry
`graftwood-cache`, and the shipped `graftwood-server` and `gw` refuse a caller with no token (`401`), log in,
whoami, land a commit with a `read, write, land:main` token, and refuse a read-only token's write (`403`), with
the credentials file mode 0600 and no token in the tokens file.

## Next


**Next release steps:** set a real maintainer address in the `.deb` metadata and set up the
`security@` mailbox. **Publishing** the distribution recipes (a Homebrew tap, the AUR, signed apt
and yum repositories) and crates.io need accounts and keys only the maintainers hold. macOS signing and notarization stay open until the project has
a Developer ID.

Follow-up the agent skill makes plain: `CommitConflict` still ends in a fresh clone, since its ref
has moved on without the working copy. `--json` covers every command except `gw git` and
`gw skill`.

The performance TODO below, which came first, is done. The other thing phase 4
measured is that reopening 10,000 changesets takes about
40 ms, so holding the whole log in memory is fine at this size; paging it from
the store is the change for a repository of millions (P3 under Architecture review).

## Performance TODO

Phase 4 made the repository durable and measured what that costs
([`benchmarks/README.md`](benchmarks/README.md)). **The numbers are not good
enough yet, and this is the work to do about it,** roughly in order of payoff.
Each item has the measurement behind it and the levers to try. Every figure is
from one Apple Silicon laptop, where a full flush costs about 5 ms; measure on a
Linux machine too, before and after, because the shape of the problem may be
different where a flush is cheap.

1. **Durable import was about 4× slower than git: done.** One file per object
   with its own flushes took 1.8 s against git's 0.44 s for 1,000 files. The
   segment object store (a new data directory's default; a `FORMAT` 1 directory
   still opens as before) writes a batch as one hashed frame and flushes once:
   the import is now 47 ms for 1,000 files and 437 ms for 10,000, about nine
   times faster than git's on the macOS laptop (about four times on Linux, where
   git's import is quicker too), and a durable clone no longer opens a file per
   object. A directory made before segments is not converted.
2. **A durable commit took about 35 ms, and the write lock serialized them: done.**
   A commit is now about 21 ms alone, and eight concurrent commits take 84 ms
   where they took 358 (77 to 207 ms against 325 on 10,000 files; the figure moves a lot). What changed: the
   concurrent benchmark; a landing is one metadata commit; SQLite really flushes
   on macOS (a durability fix that cost 10 ms a commit); the segment store; and
   group commit, where writers share a flush through a combiner, and a landing
   runs whole inside the group so it cannot lose a race (32 concurrent landers
   all succeed first try). What group commit does not do: make a lone writer
   faster, or share flushes between writers that arrive apart. A failed flush
   leaves memory ahead of the disk until the restart it already requires
   (`graftwood-persistence.md#group-commit`). The 10,000-commit sequential run
   has not been repeated.
3. **Reads go to disk and hash everything: measured, and it was not the problem.**
   An instrumented durable clone of 10,000 files spent about 635 of its 727 ms
   writing the checkout's files one at a time on the client; the server's reply,
   with its reads and hashes, took 2 to 60 ms. So the hashing, tree-cache and
   parallel-read levers were not built, and `gw` now writes a checkout on eight
   threads (`clone` and `update`): the full clone is 429 ms (was 727; git 2.5 s)
   and the one-directory clone 59 ms (was 85). The remaining clone time is
   mostly the filesystem creating 10,000 files. If a server-side read ever shows
   up in a profile, a tree cache is still the lever.
4. **`gw commit` in a 10,000-file tree took as long as git's `commit -a`: faster,
   and still O(files).** An instrumented commit spent 18 of 26 ms scanning the tree
   and about 6 loading and saving a 3 MB JSON state file. The scan now lists
   directories in parallel, and the state is binary (`.gw/state`; the old JSON is
   read and migrated): the in-memory commit is 10.7 ms against git's 29.5, and
   the durable one 39 ms (was 52). The commit still stats every file, as git
   does, so its cost follows the tree, not the change. Fixing that needs a
   filesystem watcher, which belongs to phase 5's daemon.
5. **Make the measurements trustworthy: done.** The
   chart generator is in the repository (`graftwood-bench --chart`, from the
   `--json` files of a run); every cell can show its fastest and slowest run
   (`--spread`), which found git's commit varying 4.6× within one run and the
   durable commit's slowest run at 4× its fastest; a check on *relative* cost
   (`--check`: durable against git, eight commits against one, each at its fastest
   run, with loose limits documented beside the measured values) runs in CI on
   Linux, where the tables are on the run's summary. The first Linux run passed
   every budget with wide margin, and its numbers are in `benchmarks/README.md`.

Each of these should start from a failing benchmark or test that shows the
number, and end with the number in `benchmarks/README.md` changed.

## Architecture review

An architecture review after v0.2.9 (access control and text merge) read the hot paths and found the work
below. Each item has an id, so a plan, a pull request, or a benchmark can name it. Where an item says
**measured**, a number backs it; the rest are read from the code and start, like the performance work above,
from a failing benchmark or test that shows the problem. Size is a rough guide: **S** is days, **M** a
phase, **L** a phase with a format decision.

### Wave 1: small and high impact

| Id | Item | Why | Size |
| --- | --- | --- | --- |
| P1 | **Run the heavy reads off the async threads.** Put `log`, `diff`, `blame`, `stat`, `tree`, and `read_file` behind `spawn_blocking` and a small gate of their own. | Only `fetch_objects` and writes leave the tokio workers today; a few long blames can pin every worker, and with them the health check. | S |
| P2 | **Plan a `Land` outside the write lock.** Plan under the read lock, as `Rebase` does; take the write lock only for the compare-and-swap; re-plan on a lost race. | `land` plans inside the combiner's exclusive section, so tree reads and, since phase 20, a text merge of up to three 4 MiB blobs run with every reader and writer blocked. | M |
| S1 | **Refuse a closed server on plain HTTP unless told a TLS proxy is in front** (`--behind-tls`, or TLS in the server). | A server with `--tokens-file` listens on any address today with only a warning, so tokens can cross a network in the clear. Mirrors `--allow-insecure-http` in `gw`. | S |
| S2 | **Authenticate before shedding,** and add per-token concurrency limits. | The shed gate runs outside the auth guard, so unauthenticated floods take queue slots from real callers. | S |
| S3 | **Stop returning internal detail in errors.** A generic message to the caller, the detail and a request id in the log. | `StorageError` carries `error.to_string()` to the client, with filesystem paths and SQLite text. | S |
| S4 | **A body-read timeout** on top of the header timeout. | A caller can trickle a body and hold an in-flight slot. | S |
| M2 | **Make token reload deterministic in tests:** inject the interval or the clock. | The auth tests sleep (about 8 s) and a CI flake came from the reload race; the race is fixed, the sleeps remain. | S |

### Wave 2: see what is happening, then measure it

| Id | Item | Why | Size |
| --- | --- | --- | --- |
| M1 | **Observability:** structured logs with request ids (`tracing`), a Prometheus `/metrics` route behind the `read` scope (requests, shed, lock waits, write-group sizes, auth failures), and an audit log of ref moves and auth failures. | There is no metrics or tracing dependency and no access log; an operator cannot say why a request was slow or who is failing to authenticate. | M |
| O5 | **Benchmarks for the new risks:** a 100,000-entry flat directory, opening a repository of 10 million changesets, and blame under write load, each with a budget in CI. | The current budgets cover import, clone, and commit. Wave 3 items need numbers to start from and to hold. | M |
| M3 | **Fuzz and property-test the decoders:** `decode_changeset`, `decode_tree`, `decode_frames`, the frame and token parsers, in CI and nightly. | They read untrusted bytes from servers and clients; there are no fuzz targets or property tests. | S |

### Wave 3: before 1.0, because they change stored bytes

| Id | Item | Why | Size |
| --- | --- | --- | --- |
| P3 | **Page the log.** Keep a slim record in memory (id, parents, generation, root tree, a row id), load a changeset's change list from the store on demand, and persist the derived data so opening does not replay. | `log: Vec<LogEntry>` holds every changeset's full change list, and opening decodes and derives all of it, so memory and startup grow with the changes ever made. This is the first limit a busy repository reaches. | L |
| P4 | **Directories that do not rewrite whole.** First a decoded-tree cache; then fan out a large directory (prefix-sharded or hash-array-mapped trees). | A tree is one sorted list and `derive_root_tree` loads, rewrites, and re-hashes the whole touched directory, so one change in a 100,000-entry directory costs the directory. | L |
| P6 | **Compression** of blobs and transfer frames (zstd, per blob or per frame). | There is none; text-heavy monorepos give capacity and bandwidth back several times over. | M |
| P7 | **Garbage collection and segment compaction:** mark from refs, sweep offline. | Unreferenced objects from lost races and failed lands accumulate, and segments never shrink. | M |
| P5 | **Bound memory by bytes.** A byte-budget gate on in-flight fetch and upload, streamed uploads, an LRU on the path-history memo, and a persisted object index. | A fetch builds up to 64 MiB and an upload buffers up to 1 GiB, 256 in flight; the path memo never evicts; opening scans every object's header. | M |
| C6 | **Retire the `Files` object layout** if no released version wrote it, and say so in the format notes. | Two object stores ship and one is the legacy default of a directory made before segments. Check the release history before deleting. | S |
| S5 | **Record who landed:** stamp `landed-by` where a rebase makes a changeset, and keep a durable ref-update log with the principal. | `principal` is stamped on create and chain only, and `author` is forgeable, so a landed, rebased, or reverted change does not say who did it. The ref log also gives reflog-style recovery. | M |

### Wave 4: simplify

| Id | Item | Why | Size |
| --- | --- | --- | --- |
| C1 | **Extract `graftwood-client`** (`ServerClient`, `Tls`, `Forwarded`, the credentials) from the CLI crate. | The daemon, the cache, and the tier crate depend on all of `graftwood` (the CLI, git bridge, skill, working copy) to get one client. | M |
| C3 | **Declare each route once,** with its required scope, and build the router from the table; drop the test that greps the source. | Routes are listed in the router, in `rules.rs`, and in a test that reads `api/mod.rs`. | S |
| C4 | **An `ErrorCode` enum in the protocol** shared by server, client, and skill. | `ApiError::parts` matches `error.code()` strings and the skill test keeps a hand-copied list. | S |
| C2 | **Split `Repository`** into a log and refs core and a write-group coordinator. | `repo/mod.rs` is 1,253 lines, and the re-entrant `in_group` flag with a panic reset is the symptom. | M |
| C5 | **One typed request helper in `ServerClient`.** | 871 lines of near-identical methods. | S |
| C7 | **Move each command out of `cli/mod.rs`** into `commands/`. | The `Command` enum and its handlers are 1,064 lines in one file. | S |
| M4 | **Region coverage, or exclude trivial `Display` and `map_err` lines,** and keep the 90% floor. | Tests were added three times in phase 21 only to lift error-mapping lines. | S |
| M5 | **Archive finished plans.** Keep specs and ADRs as the live set. | About 11,000 lines of specs, plans, and ADRs against 27,000 of source; finished plans are history. | S |
| M6 | **One constant for the minimum `gw` the skill asks for,** derived from the workspace version. | The skill states a version and a test caps it by hand. | S |

### Wave 5: features and larger design work

| Id | Item | Why | Size |
| --- | --- | --- | --- |
| O1 | **Structured conflicts:** return the conflicting hunks, not only the paths, so an agent can resolve in place. | `MergeConflict` lists paths, and the skill's recovery is a fresh clone. Probably the largest agent-workflow gain left. | L |
| O2 | **Idempotency keys for `Land`.** | A lost response makes a retry land a second rebased copy; agents retry on timeouts constantly. An open question in the rebase spec. | M |
| O3 | **An event stream** (`ListEvents` with a cursor), written with the change. | CI and products poll refs today; the hosting spec describes it. | M |
| O4 | **Read replicas** by log shipping, using the cache tier's pattern for objects. | SQLite in exclusive mode and an in-memory log keep reads on one process. | L |
| S6 | **Read rules below the repository.** | `read` is all of the repository, and object fetch by hash cannot be limited by path. Needs a design (reachability-checked fetch, or short-lived signed references) before it needs code. | L |
| S7 | **Guard the cache:** a Unix socket or loopback unless the operator opts in, or a bearer for its own clients. | A cache serves every object it holds to anyone who reaches it. | S |
| S8 | **A vetted random source** (`getrandom`) for tokens, instead of reading `/dev/urandom`. | Unix-only today; a small dependency decision. | S |

### How these fit with the rest

- Wave 1 and 2 first: they are small, and wave 2 makes the rest measurable.
- Do P3, P4, P6, and P7 together as one format decision, with C6, so the stored format changes once
  before 1.0.
- C1 helps everything after it: smaller dependency graph, faster builds for the tier crates.
- S6 and the roadmap's **Virtual checkouts** and **object chunking** are separate design questions, listed
  under Later.

## Later

Virtual checkouts, object chunking for very large files, and read rules below
the repository (S6 above).

## Out Of Scope

- Replacing git for ordinary repositories.
- Offline-first operation and branch-heavy workflows.
- Code review, code search, and CI themselves. Graftwood provides the APIs
  they need.
