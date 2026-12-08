# Plan: Network tiers

- **Status:** Draft (phase 10)
- **Specification:**
  [`../specs/graftwood-network-tiers.md`](../specs/graftwood-network-tiers.md)
  and [`../specs/graftwood-network-security.md`](../specs/graftwood-network-security.md)
- **Builds on:** [`graftwood-client-daemon.md`](graftwood-client-daemon.md)

## Goal

Let the pieces run on more than one machine: TLS in the clients, a
`graftwood-cache` that only sees object reads, load shedding in the server,
`unix:` listeners for the server and the cache, and a single remote that is set
once. A single machine with no cache behaves as it does today.

## Non-goals

As in the spec: server-side TLS, authentication (the hosting spec), several
repositories in one process, replicating the log or refs, cache coherence, a cache
on the write path, HTTP/2, and cache warming.

## Decisions to confirm in review

1. **Safety first, topology last.** The security requirements (tasks 2 to 4) and
   the server's load shedding (tasks 5 and 6) land before any new tier exists, so
   no intermediate state of `main` is less safe than today. The cache is task 12.
2. **`processed` ships first** (task 1). Shedding and the retry rules both depend
   on it, and it is the only protocol change.
3. **One shared "fetch once, verify, bound" implementation** (task 11). It is
   extracted from the daemon's `objects/`, `proxy/fetch.rs` and `bound/` into a new
   crate `graftwood-tier`, used by the daemon and the cache. The alternative,
   depending on `graftwood-daemon` from the cache, would pull a watcher and a disk
   store into a memory-only service. The extraction is its own task with no
   behavior change, proven by the daemon's existing tests passing unchanged.
4. **Listeners are one module** (task 8): `graftwood-tier::listen` parses
   `--listen`, checks a socket directory, removes a stale socket, checks the peer,
   and applies `--allow-remote-clients`. The server, the cache and the daemon use
   it, so the three cannot disagree. The daemon's current socket checks move into
   it unchanged first.
5. **A `unix:` server is recorded as the socket path** (task 9), the second option
   of the spec's open question. `gw` compares `unix:/path` strings with the
   daemon's `upstream`. It is simpler, and a socket path is already a stable name
   on one machine. This closes that open question, and the spec is amended.
6. **The TLS library is chosen in an ADR first** (task 10), by measurement:
   binary size, the musl static build, and the cross-compile of the four package
   targets. The candidates are `rustls` with `ring` and with `aws-lc-rs`. The ADR
   is its own pull request, because nothing after it should start before it.
7. **`ureq` stays the client** if it can take a `rustls` config and a custom root
   store (task 10's spike). The fallback is `ureq`'s own TLS feature with a
   connector, then a small client of our own, in that order.
8. **The server's bounds are one set** (not per route class), as the spec
   defaults. Task 6 records the measurement that would justify splitting them.
9. **The protocol goes to 1.4** (task 1), additive: one optional field.

## Design

**Where the code goes.**

- `graftwood-proto/src/failure/`: `processed` on `Unavailable`.
- `graftwood-server/src/`: new `limits/` (in-flight, queue, connections,
  timeouts); `config/` gains the flags; `http/` applies the limits before it
  reads a body.
- `graftwood-tier/` (new, `publish = false`): `listen/`, `bound/`, `fetch/`
  (single flight, verification), `generations/` (the two-generation memory store
  the cache uses; the daemon keeps its disk store and shares the policy).
- `graftwood-cache/` (new): `main.rs`, `config/`, `routes/`.
- `graftwood/src/remote/` (new): `gw remote`, the config files, the precedence
  rule. `client/` gains the retry rules, TLS, `unix:`, and the `http://` check.
  `workcopy/` gains the checkout path rules.
- `graftwood-daemon/`: `--cache`, `--ca-file`, and the shared pieces.
- `benchmarks/`: a clone-through-cache scenario.

**What stays put.** Every payload but `Unavailable`, `Repository`, the engine,
and every existing test. With no cache, no TLS and no `unix:`, nothing a user
runs changes except the new refusals the security spec lists.

**Test seams.**

- A `FlakyUpstream` test server that can answer `Unavailable` with either
  `processed` value, drop a connection after it has read a request, and return a
  forged object. One fixture serves the retry, cache and daemon tests.
- A request-recording wrapper around the server, so a test asserts which routes
  each tier received and how many.
- A test CA made at test time (with `rcgen`, a dev-dependency) that can issue a
  good, an expired, and a wrong-host certificate. No certificate is committed.
- A TLS-terminating test proxy in front of the plain server, since the server
  speaks no TLS.

## Tasks, in order

Each task is test-first and its own pull request, stacked. Paths are under
`crates/`.

1. **Protocol 1.4: `processed`.** Add `processed: Option<bool>` to `Unavailable`
   in `graftwood-proto/src/failure/`. Tests: the serde form is pinned with and
   without the field; a 1.3 body without it decodes as `None`; a 1.3 client binds
   to a 1.4 server and the reverse is refused as today; the daemon's own
   `Unavailable` now sets `processed: false`, since it refuses before forwarding.
   Docs: `graftwood-api.md`.
2. **Checkout treats a tree as untrusted.** In `graftwood/src/workcopy/`, one
   function validates every path before any write. Refuse `..`, an absolute path,
   a `.gw` component, and a write through a symlink that leaves the working copy.
   Tests, over both `clone` and `update` and over a hostile `ListTree` answer
   served by a fake server: each case is refused, nothing is written (the
   directory is byte-identical, or absent for a clone), and the error names the
   path. Existing symlink and collision tests pass unchanged.
3. **Refuse unsafe addresses.** `--allow-remote-clients` on the server (and, in
   task 12, the cache) and `--allow-insecure-http` on `gw` and the daemon.
   Tests: a non-loopback TCP `--listen` exits with a message and binds nothing;
   with the flag it starts and prints that nothing identifies callers; loopback
   and `unix:` need no flag; an `http://` URL whose host is not loopback is
   refused by `gw` and the daemon, an `https://` one is not, and `localhost`,
   `127.0.0.1` and `[::1]` are loopback. Docs: the server and daemon READMEs.
4. **Check the base before uploading.** In `commit`, `import` and `update`, `gw`
   asks the server whether the working copy's base changeset exists before it
   sends any blob. Tests: a working copy pointed at a server that lacks the base
   stops with an error naming both URLs, and the recording server saw only that
   question; a normal commit makes one extra request and uploads as before; a
   fresh clone has no base and skips the check.
5. **Load shedding: in-flight and queue.** `graftwood-server/src/limits/` with
   `--max-in-flight` (256) and `--max-queued` (64), applied in `http/` before the
   body is read. A request that cannot be queued is answered 503 with
   `Unavailable { processed: Some(false) }`. `/healthz` and `/v1/version` bypass
   the limit. Tests, with the limits set to 1 and 1 and a handler held open by a
   latch: the third request is shed; a shed `UpdateRef` changed nothing; health
   still answers; reads and writes share the bound, so a held clone cannot starve
   a `Land` beyond the queue; a `Land` counts when it starts, not when it takes
   the write lock; the defaults are pinned in a config test.
6. **Load shedding: connections and timeouts.** `--max-connections` (1024), a
   ten-second header timeout, a thirty-second body-stall timeout. Tests, with the
   timeouts set small through a config seam: N idle connections that send no
   header are closed by the timeout; a body that stalls is closed; at the
   connection bound a new connection is refused or closed and an existing request
   still completes; `/healthz` answers throughout. The same task records, in the
   PR, a measurement of a clone burst against a `Land`, and whether separate read
   and write bounds would help (decision 8).
7. **Client retries, direct and through a daemon.** In `graftwood/src/client/`,
   one retry policy for both paths. A read retries any `Unavailable`. A write
   retries only `processed: Some(false)`; for any other `Unavailable` on
   `UpdateRef`, `Land`, `Rebase`, `Revert` and `CreateChangeset` the client asks
   the server (`ResolveRef`, `GetChangesets`) and decides. Tests with
   `FlakyUpstream`: a direct `gw commit` succeeds when the server recovers within
   its attempts, and gives up with the last error otherwise; a `Land` whose
   connection is dropped after the request was read lands exactly once (the
   server's log is asserted); a shed `Land` is retried and lands once; a repeated
   `UpdateRef` that had already succeeded is reported as success, not as a conflict
   with itself; a daemon that gets `Unavailable` from its upstream still never
   falls back around it.
8. **One listener module.** Create `graftwood-tier` with `listen/`. First move the
   daemon's socket directory checks and stale-socket handling into it with no
   behavior change (the daemon's tests pass unchanged). Then add: `unix:` and TCP
   parsing, `--listen` given twice, a peer-user check on accept (`SO_PEERCRED` on
   Linux, `getpeereid` on macOS), and the directory rules from the spec. Tests: a
   directory that is a symlink, group-writable, or owned by another user is
   refused before anything is written; a stale socket is replaced and a live one
   is refused; the mode is `0600`; the peer check refuses a connection whose uid
   differs, through a seam that lets a test supply the peer's uid. `unsafe` stays
   forbidden, so the peer lookup uses an existing safe crate; the dependency is
   justified in `Cargo.toml` as `CLAUDE.md` requires, and if none is acceptable
   the task stops and reports.
9. **The server and `gw` on a Unix socket.** The server uses `listen/`. `gw` and
   the daemon accept `unix:/path` where they accept a server URL, through the
   client's `Transport`. `gw` checks the peer of a daemon it connects to. A
   `unix:` remote is recorded and compared as the socket path (decision 5).
   Tests: the full API suite and a clone, commit and update run once over a
   socket; two servers on two sockets and two data directories run at once; `gw`
   refuses a daemon whose peer is another user; a daemon whose `upstream` is a
   different socket is skipped. The spec's open question is amended.
10. **TLS.** First pull request: an ADR comparing the libraries by binary size,
    the musl static build and the four package targets. Second: `https://` in
    `gw` and the daemon, `--ca-file` and `GRAFTWOOD_CA_FILE` replacing the platform
    roots, no option to skip verification. The proto crate's dependency check must
    still pass. Tests with the test CA and a TLS-terminating proxy: clone, commit
    and update work with a certificate from the named CA; each of an unknown CA, an
    expired certificate and a wrong host fails with a distinct, clear error; with
    `--ca-file` set, a certificate from a public-style CA the file does not name is
    refused; a daemon with an `https://` upstream passes the existing daemon tests
    unchanged; no flag or variable disables verification (a test greps the
    argument parser's names). CI builds the musl and package targets with the new
    dependency.
11. **Extract the shared tier code.** Move single flight, verification and the
    upstream bound from the daemon into `graftwood-tier` (`fetch/`, `bound/`), and
    the two-generation policy into `generations/`, parameterized over a store. No
    behavior change. Tests: the daemon's `objects`, `proxy` and `bound` tests pass
    unchanged and the moved unit tests move with the code; coverage per file stays
    at least 90%.
12. **`graftwood-cache`.** New crate and binary. `--listen`, `--upstream`,
    `--max-bytes`, `--upstream-concurrency`, `--max-queued`, `--ca-file`,
    `--allow-remote-clients`. It serves `POST /v1/objects` and answers every other
    route 404. The spec also names `HasObjects`, but the server has no route for it
    today (the routes are in `graftwood-server/src/api/mod.rs`), so the cache
    serves only what exists; see the first open question. Memory-only, two generations.
    Verifies every upstream object. Shares one upstream fetch among concurrent
    requests. Tests: a miss fetches once and a hit does not; eight concurrent
    requests for one object cost one upstream request; a forged upstream object is
    neither stored nor returned and is answered `CorruptObject`; every other route, including the
    ref, log and write routes, is a 404 and reaches no upstream; at its bound it
    answers `Unavailable { processed: Some(false) }`; a restart empties it and the
    same clone is byte-identical; the bytes held stay under `--max-bytes` under a
    stream of distinct objects; SIGTERM exits cleanly, as `server/tests/binary.rs`
    does.
13. **The daemon uses a cache.** `--cache URL` on the daemon. `GetObjects` goes to the cache, every other call to `--upstream`. A cache that
    answers `Unavailable` or cannot be reached is retried with backoff and the
    daemon never fetches from the server instead. `DaemonInfo.upstream` stays the
    server. Tests with request recorders on both: each route reaches only the tier
    the spec names; a write sent through a daemon never reaches the cache;
    eight daemons on separate stores, one cache, one changeset, and the server's
    object-request count is one per object; a saturated cache is retried and the
    server's object count does not grow; `gw` through a daemon with a cache uses
    that daemon, and one whose `upstream` is another server is skipped.
14. **The remote.** `graftwood/src/remote/`: `gw remote`, `gw remote set URL`
    with `--user`, `gw remote check`; `.gw/config` and the user's config file (the
    path from `XDG_CONFIG_HOME`, else `~/.config`); the precedence order; a URL
    with userinfo refused; `gw clone` recording the remote and accepting one as an
    argument; the daemon reading the user's config for `--upstream`; a working copy
    with only `.gw/state` gaining `.gw/config` on its next state write, and no
    other command rewriting it; a changed remote failing on a base the new server
    lacks (task 4's check). Tests: one for each pair of neighbours in the
    precedence list; `set` does not contact the server and `check` does; a
    password URL fails and writes nothing; a pre-phase working copy keeps working
    and gains its config; moving a working copy to a server with the same history
    lands there, and to one with a different history stops naming both URLs and
    changes nothing; `gw clone ./dir` with only a user remote; a daemon with no
    `--upstream` uses the user's remote and never a working copy's.
15. **Benchmarks and docs.** A `graftwood-bench` scenario cloning through a daemon
    and a cache, with a `--check` budget on the extra hop; the burst-against-`Land`
    test with a stated bound; results in `benchmarks/README.md`; READMEs for
    `graftwood-tier` and `graftwood-cache`; the install guide and packaging plan
    amended for the new binary (a `graftwood-cache` package goes in the server
    packages, not the laptop ones); `ROADMAP.md`, the spec's status,
    `docs/specs/README.md`, the architecture's phase entry, and this plan's
    checklist updated.

## Verification

- Focused, per task: `cargo test -p <crate> <filter>`.
- Always: the four contract commands in `CLAUDE.md`, the MSRV build, `cargo deny`,
  and `.github/scripts/check-file-coverage.sh 90`.
- Tasks 8, 9 and 12 run on Linux and macOS in CI, since the peer check and the
  socket rules differ by platform.
- Task 10 builds every package target, including musl, before it merges.
- The benchmark budget (task 15) is checked on the Linux job.

## Risks and open questions

- **`HasObjects` has no route.** The API spec lists it and the network tiers spec
  sends it to the cache, but the server serves only `POST /v1/objects` for
  objects, and a client learns what is missing from `PutBlobs`. Either the spec
  drops `HasObjects` from the cache and daemon routing (the plan's assumption), or
  the operation is added first as its own change. This is a spec amendment to make
  before task 12, in the same pull request as this plan's acceptance.
- **`ureq` and TLS.** If it cannot take a custom root store, task 10 grows by a
  client of our own (decision 7). The spike is the first commit of that task.
- **The peer check without `unsafe`.** It needs a safe wrapper around
  `SO_PEERCRED` and `getpeereid`. If no maintained crate with a compatible
  license exists, the options are a narrowly scoped `unsafe` in one crate with a
  `// SAFETY:` comment (which `CLAUDE.md` allows in its own commit) or dropping the
  check to the directory rules alone. That is a call for review, not the plan.
- **Dropped connections and `Land`.** Task 7's "ask the server" depends on a
  `Land` being recognizable afterward. If the landing's changeset ids are not
  derivable by the client, the client may need an idempotency key, which is a
  protocol change. Task 7 starts by checking, and says so in its PR.
- **Shedding order.** Counting a request before it reads its body is only possible
  if the HTTP layer exposes it. If `axum` cannot, shedding moves to a tower layer
  or the accept loop; the tests do not change.
- **Cache memory accounting.** The bound counts object bytes, not allocator
  overhead. Task 12 measures resident size against `--max-bytes` and documents the
  ratio.
- **A cache serving one repository.** The cache cannot tell whose objects it holds,
  by design. It must not be shared between repositories until the hosting spec's
  tickets say so, and its README says that.

## Checklist

- [ ] Spec accepted
- [ ] Protocol 1.4: `processed`
- [ ] Checkout treats a tree as untrusted
- [ ] Unsafe addresses refused
- [ ] Base checked before upload
- [ ] Load shedding: in-flight and queue
- [ ] Load shedding: connections and timeouts
- [ ] Client retry rules
- [ ] One listener module, peer check
- [ ] Server and `gw` on a Unix socket
- [ ] TLS: ADR, then clients
- [ ] Shared tier code extracted
- [ ] `graftwood-cache`
- [ ] Daemon uses a cache
- [ ] The remote
- [ ] Benchmarks, docs, roadmap
