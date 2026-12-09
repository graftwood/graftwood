# Plan: Network tiers

- **Status:** Done (phase 10)
- **Specifications:** [`../specs/graftwood-network-tiers.md`](../specs/graftwood-network-tiers.md)
  and [`../specs/graftwood-network-security.md`](../specs/graftwood-network-security.md)
- **Builds on:** [`graftwood-client-daemon.md`](graftwood-client-daemon.md), whose daemon the
  cache shares code with, and the release packages of
  [`graftwood-packaging.md`](graftwood-packaging.md), which gain a `graftwood-cache` binary.

## Goal

Let the pieces run on more than one machine: TLS in the clients, a regional
`graftwood-cache` for object reads, load shedding in the server, Unix-socket listeners, one
remote set once (`gw remote`), and the security rules the second spec states. A single
machine with no cache behaves as it does today.

## Non-goals

As in the specs: server-side TLS, authentication, replicating the log, HTTP/2 or gRPC, and a
cache on the write path. Also **not in this phase**: a `Retry-After` header, a cache that
boots from a snapshot, and per-route-class server bounds (the specs' open questions).

## Decisions to confirm in review

1. **TLS is `rustls` through `ureq`'s own feature, with the `ring` provider** (task 2,
   ADR 0005). `ureq` is already the only HTTP client, so no second one is added; `ring` builds
   with `musl-gcc`, which the static packages already use, where `aws-lc-rs` needs a heavier C
   and assembly build. The root store is the `webpki-roots` bundle (Mozilla's), because the
   platform-verifier route pulls a per-OS native dependency that does not cross to the static
   build; `--ca-file` replaces it, as the spec says. The ADR records the binary-size
   difference measured in the task.
2. **`processed` is an optional `bool` on the `Unavailable` error body,** serialised only
   when it is `Some(false)`; absence means "unknown". It is a minor protocol bump (1.3 to
   1.4). Older clients ignore it, and a newer client treats an absent field as "do not repeat
   a write blindly".
3. **The server's bound is one `tower` layer in front of the router,** a semaphore for
   in-flight requests and a bounded wait queue, with `/healthz` and `/v1/version` routed
   outside it. Connection limits and the header and body timeouts are set on the listener
   (a connection counter, and `hyper`'s header-read timeout), not per request.
4. **The Unix listener is shared code.** `graftwood-server` and the new cache bind through one
   `listen` module (TCP or `unix:`), which holds the directory and peer checks the daemon's
   `socket` module already has. Whether that is a new small crate or a module the daemon
   re-exports is decided in task 3; either way there is one implementation.
5. **The cache is the daemon without a disk, a watcher, or a socket.** Task 4 extracts the
   daemon's "fetch once, verify, bound" into a crate both use (`graftwood-tier`), so the two
   tiers cannot disagree; the daemon's tests pass unchanged on the extraction before the cache
   is built on it.
6. **The remote's file format is `key = value` lines,** not TOML, so no parser dependency is
   added: `remote = https://host`. `.gw/config` and the user's file share it.
7. **A `unix:` server URL is recorded as the socket path** (`remote = unix:/run/graftwood/a.sock`)
   and compared with a daemon's `upstream` by path, the simpler of the spec's two options.
8. **Peer credentials** use `SO_PEERCRED` on Linux and `LOCAL_PEERCRED`/`getpeereid` on macOS,
   read through the `libc` crate that the daemon already links, behind one function.

## Tasks

Each ends with the four contract commands green and per-file coverage of 90%.

### 1. Load shedding, `processed`, and direct-client retry
Tests first: a server with `--max-in-flight 1 --max-queued 0` answers a second concurrent
request `Unavailable` with `processed: false` while `/healthz` still answers; a shed
`UpdateRef` changed nothing; slow connections are closed by the header timeout; a burst of
clones does not delay a `Land` past a budget. Then the layer, the flags, the field, and the
direct client's retry under the spec's read/write rules.

### 2. TLS in the clients
ADR 0005, then tests against a TLS test server with a CA made in the test (`rcgen` as a
dev-dependency): `https://` works with `--ca-file`; an unknown CA, an expired certificate, and a
certificate for another host fail with a clear error; a CA file replaces the platform roots; and
a non-loopback `http://` URL is refused without `--allow-insecure-http`.

### 3. Listening: the remote-clients guard and Unix sockets
`--allow-remote-clients`, the startup notice, and `unix:` for the server and `gw`: mode `0600`,
directory checks, stale and live sockets, two listeners at once, the peer check on accept, and
`gw`'s check of a daemon's peer.

### 4. `graftwood-cache`
Extract the shared tier code, then the crate: the one route, memory generations, upstream bound,
verification, and the 404 for everything else.

### 5. The daemon's `--cache`
`GetObjects` to the cache and everything else to the server, recorded by a test; retry the cache,
never the server; `DaemonInfo.upstream` unchanged. The eight-daemons-one-server-fetch test.

### 6. `gw remote` and one upstream
`gw remote [set|check]`, `.gw/config` and the user's file, the precedence order tested pairwise,
`gw clone` recording the remote, the daemon using the user's remote, migration of a working
copy's `.gw/state`, and the moved-server and base-changeset checks.

### 7. The tree-safety rules
Tests over `clone` and `update` for `..`, absolute, and `.gw` paths and escaping symlinks (most
already pass: the task makes them a stated, tested rule), and the credential-origin rule for a
foreign `.gw/config`.

### 8. Benchmark, packaging, and the record
A `graftwood-bench` scenario that clones through a daemon and a cache; `graftwood-cache` in the
packages; the specs Implemented, this plan Done, the roadmap.

## Verification

Per task, its tests and the contract commands, plus the packaging workflow for task 8. For each
guard (the bound, the certificate checks, the peer check, the precedence order, the 404) a
mutation that breaks it must fail a test; the PRs list them.

## Risks

- **`ring` on the static builds.** Task 2 builds the musl targets before anything else rests on it.
- **Test certificates in CI** need no network and no clock dependence beyond an expired one made
  with a fixed past date.
- **Scope.** The two specs are large; a task that cannot be finished with its tests is cut back
  and recorded under "What changed in the build", never merged half-done.

## Completion checklist

- [x] 1. Load shedding, `processed`, direct retry.
- [x] 2. TLS in the clients.
- [x] 3. Listen guards and Unix sockets.
- [x] 4. `graftwood-cache`.
- [x] 5. The daemon's `--cache`.
- [x] 6. `gw remote`.
- [x] 7. The tree-safety rules.
- [x] 8. Benchmark, packaging, record (the packages are built and checked on a clean system in CI
      on the PR; the release itself is item 9).
- [x] 9. A dry-run release of the changed packages. The release workflow gained a `dry_run`
      input (any branch; tags, releases and attests nothing) and ran from `phase10/record`
      (run 48058339856): validation, all five package legs on native runners with the package
      check (which starts `graftwood-cache` and clones through it), the libc benchmark, and a
      summary job that checks `SHA256SUMS`, the file counts, and `graftwood-cache` in the
      server `.deb`. All succeeded.

The decisions above held except for these:

- **`graftwood-listen` and `graftwood-tier` are two new crates,** not one. Sharing the bind
  and peer rules (decision 4) needed one; sharing the fetch-once, verify, bound machinery
  between the daemon and the cache (decision 5) needed the other, extracted from the daemon
  with its tests. `graftwood-cache` is the third new crate, and it is published to no one.
- **The cache's store is the daemon's two-generation memory store,** `Generations`, over
  `MemoryObjectStore`: a bound in bytes with no disk, as decided.
- **A daemon reads the user's remote, never a working copy's.** One daemon serves many working
  copies, so `--upstream` falls back to the user's config and then the default; `gw` alone
  reads `.gw/config`.
- **`.gw/config` holds only `remote`.** A working copy from before gets one at its first state
  write. Moving the remote is checked by asking the new server whether the base changeset
  exists (`WrongRepository` when it does not); that is the only request sent first.
- **There is no credential to scope to an origin yet,** since `gw` has no authentication until
  the hosting spec. The origin rule is therefore tested as the part that exists: a foreign
  `.gw/config` is sent one `GET` of the base changeset and nothing else.
- **Tree safety was mostly already true.** Symlinks and `.gw` were refused; the build added the
  refusal of `..`, empty components, and absolute paths in the one function both `clone` and
  `update` write through, with a test over each hostile path. There is no end-to-end hostile
  server test: the protocol's path type refuses these before a tree can be built.
- **The cache adds latency on loopback and wins nothing there.** `cached-clone` (a fresh
  daemon, a warm cache) takes 109 ms against 89 ms for a clone through a daemon on 2,000 files
  on one laptop, one run of three: with the server on the same machine there is nothing for a
  nearer tier to save. The scenario measures what a region's second machine costs; the benefit
  is the server's bandwidth and a farther link, which this harness cannot show.
- **Packaging:** `graftwood-cache` is in the tarballs and in the `graftwood-server` `.deb` and
  `.rpm`, with no service unit. The package check starts it and clones through it. **Not done:**
  a dry-run release of the changed packages, which needs the workflow.

## Mutation checks

Each guard was broken in turn and the named tests run; every one failed a test (a hang counts
as a failure, since the test never passes).

| Guard | Mutation | Caught by |
| --- | --- | --- |
| The upstream bound | the queue limit raised by 1000 | `graftwood-tier` bound tests |
| The certificate check | a `--ca-file` ignored in favour of the built-in roots | the `graftwood` TLS tests |
| The peer check | the comparison always true | `only_the_owners_own_user_is_admitted` |
| The precedence order | the user's remote tried before the working copy's | `graftwood` `remote` tests |
| The cache's 404 | the fallback route removed | `graftwood-cache` `tests/cache.rs` |

Two of the first run's mutations were not caught, and were the checks that were wrong: the peer
comparison could not be exercised with one user, so it became a function of two ids, tested with
users that differ; and the first precedence mutation was a no-op, so it was replaced.

## After the merge

The stack merged, and the first release with `graftwood-cache` is v0.2.3. Its first attempt failed
the coverage step on a race in a binary test (the signal could arrive before the handler was
installed, losing the process's coverage); #140 fixed it and the second attempt tagged, released,
attached, and attested. Checked afterwards: `SHA256SUMS` matches the downloaded files, `gh
attestation verify` passes on the macOS tarball, and `usr/bin/graftwood-cache` is in the
`graftwood-server` `.deb`.
