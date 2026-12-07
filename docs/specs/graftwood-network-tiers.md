# Graftwood network tiers

- **Status:** Draft
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#uniform-rpcs-and-strict-tiering)
- **Related:** [`graftwood-client-daemon.md`](graftwood-client-daemon.md),
  [`graftwood-api.md`](graftwood-api.md)
- **Phase:** 10 of the [delivery
  phases](graftwood-architecture.md#delivery-phases)

This spec covers what lets the pieces run on more than one machine: a transport
that is safe to cross a network, a regional cache between daemons and the
server, load shedding in the server, and a Unix-socket listener for the server
and the cache. It changes no operation's meaning, and a single machine with no
cache behaves as it does today.

## Problem

Phases 1 to 9 run on one machine, or on several only over a trusted network.
Four things stop them going further.

1. **The wire is plain HTTP.** Every client is built without TLS (`ureq` with
   `default-features = false`), and the server speaks HTTP/1.1 only. A daemon in
   one datacentre cannot safely reach a server in another, and `gw` cannot reach
   a server over the internet.
2. **Every daemon fetches from the server.** A hundred machines in a region
   that each check out the same changeset make a hundred identical fetches of
   every object. The daemon removes the duplication inside one machine; nothing
   removes it between machines. The architecture names a regional
   `graftwood-cache` for this and none exists.
3. **Only the daemon sheds load.** The daemon bounds its upstream concurrency
   and answers `Unavailable` past it. The server has no bound at all: a burst of
   clones, or of `Land` calls that all contend on one ref, queues in the
   process until memory or latency gives out. The strict-tiering rule is only as
   good as its last tier.
4. **A cache in the middle breaks daemon matching.** `gw` sends a request
   through a daemon only when the daemon's `upstream` is the working copy's
   server. A daemon whose upstream is a cache would never match, and `gw`
   would go around it to the server, which is the stampede strict tiering
   exists to prevent.

There is also a smaller gap that several things depend on. The server listens
on TCP only, so several servers on one machine need a port each, and a server
for one user cannot be protected by a directory's permissions as the daemon's
socket is.

## Goals

- Let `gw` and the daemon reach an `https://` server or cache, and verify its
  certificate.
- Add `graftwood-cache`: a regional read-through cache for immutable objects,
  in memory, restartable empty at any time, that answers the same routes as the
  server.
- Keep strict tiering across the new tier: a client calls the nearest tier, each
  tier calls only the one above it, and each bounds its upstream concurrency.
- Make the server shed load with `Unavailable` instead of queueing without
  bound.
- Let the server and the cache listen on a Unix socket as well as TCP.
- Let a person set the upstream once, as a named remote, the way `git remote
  add origin` does, and never name it again.
- Keep the topology invisible to a client: nothing a client does changes
  because a cache exists.

## Non-goals

- **A new protocol.** The transport stays HTTP with JSON payloads. gRPC and a
  framed protocol are rejected below.
- **Server-side TLS termination.** This phase adds TLS to the clients. A server
  and a cache terminate TLS behind a reverse proxy or a load balancer, which
  every deployment of one already has; see [Transport](#transport).
- **Authentication.** Who may call is the question of the hosting spec, a draft
  that is not part of this phase. Nothing here depends on an answer, and
  nothing here prevents one.
- **Multiple repositories in one server or cache.** One process serves one
  repository, as today.
- **Replicating the log or the refs.** Mutable data is always answered by the
  server. A cache never holds it.
- **Cache coherence of any kind.** Objects are immutable and content-addressed,
  so there is nothing to keep coherent.
- **A cache on the write path.** `PutBlobs` goes to the server.

## Proposed behavior

### Topology

```text
  gw ── Unix socket ──▶ graftwood-daemon (one per machine and user)
                              │  HTTP or HTTPS
                              ▼
                        graftwood-cache (one or more per region; optional)
                              │  HTTP or HTTPS
                              ▼
                        graftwood-server (one per repository)
```

The cache is optional. A daemon's upstream is a cache or the server; a cache's
upstream is the server. Both are a URL, so the topology is configuration: a
daemon pointed at the server directly is the phase 5 arrangement, unchanged.

A cache's upstream is always the server, never another cache. One regional
tier is what the architecture describes and what strict tiering bounds; a chain
of caches would add latency and a second place for a stampede to start.

### Transport

The transport is HTTP/1.1 with JSON bodies, as the server speaks today.
Alternatives, and why not:

| Option | Why not |
| --- | --- |
| gRPC | Needs a code generator and an HTTP/2 stack in every client, for payloads that are already plain serde types. The GUI and most tools already speak HTTP. |
| HTTP/2 | The calls are a few large requests, not many small ones in parallel. Multiplexing buys little, and `gw` is a blocking client. Revisit with a measurement. |
| A framed protocol | Smallest on the wire, but every tool needs a client library, and none of them can use `curl`. |

What changes is TLS in the clients.

- `gw` and the daemon accept `https://` URLs for `--server`, `--upstream`, and
  a cache's upstream, and verify the server's certificate against the platform's
  trust roots, or against a CA file named by `--ca-file` or `GRAFTWOOD_CA_FILE`.
  There is no option to skip verification.
- The TLS library is a dependency decision for the plan and an ADR. It must be
  pure Rust or ship its own build, so the static musl packages stay static, and
  it must not reach `graftwood-proto`, which CI keeps free of transports.
- The server and the cache listen on plain HTTP. Their TLS is terminated in
  front of them, by a reverse proxy, by a load balancer, or by the platform. They
  bind to loopback or a Unix socket by default, and a server told to listen on a
  non-loopback TCP address says on startup that the connection is not encrypted.
- Objects are verified against their ids at every hop, so a hostile network
  cannot substitute a blob. TLS protects what verification cannot: the refs, the
  log, and the contents of every request from being read or changed on the way.

### The cache

`graftwood-cache` is a new crate and binary, `crates/graftwood-cache`,
`publish = false`. It serves the server's HTTP routes on `--listen`, and
forwards to one `--upstream`.

- **`GetObjects` (`POST /v1/objects`).** Answer what the cache holds, ask the
  upstream for the rest in one request, verify every received object against its
  id, keep it, and return it. Concurrent requests for the same missing object
  share one upstream fetch.
- **`HasObjects`** is answered from the cache where it can be, and by the
  upstream otherwise. A cache never says an object is missing unless the
  upstream did.
- **`PutBlobs` and every other route** are forwarded unchanged, and the response
  is passed back unchanged, errors included. Refs, the log, and derived data are
  never cached.
- **Memory only.** The store is bounded by `--max-bytes` and lives in memory. It
  evicts by generations, as the daemon's store does: two generations, a hit in
  the older one is copied into the newer, and the older is dropped when the
  newer passes half the bound. There is no per-object bookkeeping. A restart
  empties it and costs refetching, never correctness.
- **Upstream bound.** At most `--upstream-concurrency` requests in flight and a
  bounded queue behind them; a request that cannot be queued is answered
  `Unavailable`. The defaults match the daemon's.
- **Verification.** An object that does not hash to its id is never stored and
  never returned. The cache answers `CorruptObject`, as the daemon does, and
  the upstream's answer is not trusted over the hash.

The cache shares its fetch, verification, and bounding behavior with the
daemon's; the daemon is a cache with a disk store, a watcher, and a Unix socket.
Whether that is one shared crate or the daemon's modules reused is the plan's
call. What matters is one implementation of "fetch once, verify, bound", so the
two tiers cannot disagree about it.

### Telling a daemon what it fronts

`gw` goes through a daemon only if the daemon's `upstream` is the working copy's
server. With a cache in the middle the daemon's upstream is the cache, so this
spec adds an answer to a different question: which server do you serve?

- `DaemonInfo` gains `origin`: the server at the top of the chain, as a URL. A
  daemon with no cache has `origin == upstream`. This is a new field on a
  `#[non_exhaustive]` payload, which is a minor protocol bump, and `gw` reads it
  when present and falls back to `upstream` when it is not, so a new `gw` works
  with an old daemon.
- A tier learns its origin from its upstream, with a new route `GET /v1/tier`:
  `{ role: "server" | "cache", origin }`. The server answers with its own
  advertised URL (`--public-url`, defaulting to the `--listen` address); a cache
  answers with its upstream's `origin`. A daemon asks once at startup and again
  when its upstream stops answering and then answers.
- `gw` compares the daemon's `origin` with the working copy's server, with the
  same normalization as today (scheme, host, port, no trailing `/`). A daemon
  whose origin does not match is still skipped, and `gw` talks to the server
  directly, as today.

The origin is for matching only. It is not a credential, and a daemon never
connects to it.

### Load shedding in the server

The server bounds the work it accepts, so the last tier fails as the others do.

- `--max-in-flight` (default 256): requests being served at once.
- `--max-queued` (default 64): requests waiting for one of those. A request that
  cannot be queued is answered `503` with the `Unavailable` error body, as the
  daemon answers it. The client's backoff decides when to retry; a
  `Retry-After` header is not part of this phase.
- The bound counts requests, not connections. Reads and writes share it, so a
  flood of clones cannot starve a `Land`, and `Land` is counted when it starts,
  not when it takes the repository's write lock.
- `GET /healthz`, `GET /v1/version`, and `GET /v1/tier` are never shed. A health
  check that fails under load makes a busy server look dead.

A shed request has done nothing. The server answers `Unavailable` before it
reads the body, so a client can retry any call, writes included, without
asking whether it ran.

A client that talks to the server directly does not retry `Unavailable` today;
only a client going through a daemon does. Once the server sheds, that is a
gap: a busy server would fail a `gw commit` that a short wait would have
completed. A direct client retries `Unavailable` with the same backoff policy
as one going through a daemon.

### Listening on a Unix socket

`--listen` on the server and the cache accepts `unix:/path/to/socket` as well as
a TCP address. The same rules as the daemon's apply.

- The socket is created mode `0600`, in a directory that is a real directory,
  not a symlink, that belongs to the user and that nobody else can enter. A
  server refuses a directory that fails the check, before writing anything.
- A stale socket file left by a process that is not running is removed. One that
  a live process answers on is not, and the new server exits with an error.
- `--listen` can be given twice, to serve a socket and a TCP address at once.
- `gw`, the daemon, and the cache accept `unix:/path` where they accept a URL for
  a server. A `unix:` URL is a transport, so it is only for a server on the same
  machine, and it is never compared to a daemon's origin: `gw` is told which
  server a working copy belongs to by its `https://` or `http://` URL, as now.
  How an origin on a Unix socket is named is an open question below.

The socket is what makes several servers on one machine cheap: each repository
gets `/run/graftwood/<name>.sock` and no port. For a single user it also makes
the directory's permissions the access control, as it is for the daemon.

### Setting the upstream once

Today a working copy remembers the server it was cloned from, in `.gw/state`,
and commands inside it use that. Everything else needs `--server` or
`GRAFTWOOD_SERVER` on every call, or silently talks to `http://127.0.0.1:7878`.
A server that moves cannot be changed without a new clone. This section makes
the upstream something you set once.

**Remotes.** A remote is a name and a URL. `origin` is the one that matters.

```sh
gw remote add origin https://graftwood.example.com/acme
gw remote set-url origin https://graftwood.example.com/acme-new
gw remote remove NAME
gw remote            # lists them, one `NAME URL` line each
```

- `gw remote add` fails if the name exists, and `set-url` fails if it does not,
  as git's do. A URL that carries a user name or password is refused, so a secret
  never lands in a config file; how a client proves who it is belongs to the
  hosting spec.
- `gw remote add` and `set-url` do not contact the server. `gw remote check
  [NAME]` does, and prints the server's version and protocol, as `gw version`
  does today.

**Where they live, and which wins.** A remote is stored where it is set.

| Scope | File | Set with |
| --- | --- | --- |
| a working copy | `.gw/config` | `gw remote add` run inside it |
| the user | `$XDG_CONFIG_HOME/graftwood/config`, or `~/.config/graftwood/config` | `gw remote add --user` |

`gw` resolves the server for a command in this order, and the first that is set
wins:

1. `--server URL`, which may also be a remote's name;
2. `GRAFTWOOD_SERVER`;
3. the working copy's `origin`, for a command run inside one;
4. the user's `origin`;
5. `http://127.0.0.1:7878`, as today.

A command inside a working copy that finds no `origin` in `.gw/config` reads the
server recorded in `.gw/state`, so every working copy made before this phase
keeps working, and the first command that writes the working copy's state also
writes the `origin` to `.gw/config`. `.gw/config` is never rewritten by a
command other than `gw remote`.

**Cloning.** `gw clone` records the server it cloned from as the working copy's
`origin`, and accepts one as an argument:

```sh
gw clone https://graftwood.example.com/acme ./acme   # records origin
gw clone ./acme                                      # uses the user's origin
```

A person who has set the user's `origin` once types neither `--server` nor the
URL again.

**The daemon and the cache follow the same rule.** `--upstream` is a URL or a
remote's name, and with neither it, `GRAFTWOOD_SERVER`, nor a value in a config
file, the daemon uses the user's `origin`. A daemon and a `gw` run by one person
therefore share one setting. The daemon reads the user's config only, never a
working copy's, since one daemon serves many. A cache takes `--upstream` only, as
a cache is a regional service, not a user's.

**Moving a server.** `gw remote set-url` changes the working copy's `origin` and
nothing else; the changesets and objects are content-addressed and the same
wherever they are served. A working copy whose server now answers a
*different* repository is caught by the first command that talks to it: the
working copy's base changeset is not in the new server's log, and `gw` stops
with an error that names both URLs and writes nothing.

### Errors and the protocol version

`Unavailable` is the one existing error that grows a use: the server and the
cache now answer it. No new error is added. `GET /v1/tier` and the `origin`
field are new, so this is a minor protocol bump, and `IncompatibleProtocol`
works as it does today. A cache forwards the version header unchanged and
answers `IncompatibleProtocol` itself only for a version it cannot serve.

## Invariants and constraints

- **Strict tiering.** A client calls the nearest tier. A daemon calls its one
  upstream, a cache calls the server, and no tier skips another or calls one
  below it.
- **Mutable data is never cached.** The log, refs, derived data, and every write
  are forwarded on every request.
- **Objects are verified at every hop.** A cache stores and returns only objects
  that hash to their ids.
- **A cache is disposable.** Stopping it empties it, and nothing is lost.
- **No cache, no difference.** With no cache and no TLS, every command's
  behavior and output are what they are before this phase.
- **Shedding is safe to retry.** A request answered `Unavailable` did nothing.
- **No bypass.** A saturated tier is retried, never gone around. A daemon
  that gets `Unavailable` from its cache does not fall back to the server.
- **Certificates are always verified.** There is no flag to turn it off.
- **The socket is private.** Mode `0600`, in a directory only its user can
  enter, owns, and reaches without a symlink.

## Acceptance criteria

- `gw clone`, `gw commit`, and `gw update` work against an `https://` server
  with a certificate from a test CA named by `--ca-file`, and fail with a clear
  error against one from an unknown CA, an expired one, and one for another host.
- A daemon with `--upstream https://...` does the same, and `gw` through that
  daemon passes the existing daemon tests unchanged.
- Eight daemons on separate stores, in front of one cache, cloning the same
  changeset, fetch each object from the server once. The server's request count
  is asserted.
- A cache restarted empty serves the same clone byte for byte, and fetches
  upstream again.
- A cache that is handed an object not matching its id by a hostile upstream
  does not store or return it.
- `gw` through a daemon whose upstream is a cache goes through that daemon, not
  around it, and a daemon whose origin is another server is skipped.
- `gw` with an old daemon, with no `origin`, behaves as it does today.
- After `gw remote add --user origin URL`, `gw log`, `gw clone`, and a daemon
  started with no `--upstream` all use `URL` with no other setting.
- `gw remote set-url` in a working copy moves it to a new server that holds the
  same history, and `gw commit` then lands there. Moving it to a server with a
  different history stops with an error naming both URLs, and changes nothing.
- A working copy made before this phase, with a server only in `.gw/state`, keeps
  working, and gains an `origin` in `.gw/config` on its next state write.
- `gw remote add` with a URL carrying a password fails and writes nothing, and
  the precedence order above is pinned by a test for each pair of neighbours.
- A cache at its `--upstream-concurrency` bound answers `Unavailable`, and the
  daemon retries the cache, never the server.
- A server past `--max-in-flight` and `--max-queued` answers `Unavailable`,
  `GET /healthz` and `GET /v1/tier` still answer, and a shed `UpdateRef` changed
  nothing.
- A `gw` talking to a server directly retries an `Unavailable` and succeeds when
  the server recovers within its attempts.
- A burst of concurrent clones does not delay a `Land` past a stated bound, in
  a test with a measured budget.
- A server and a cache on a Unix socket serve the full API test suite with the
  socket in a private directory, refuse a directory that is a symlink or that
  another user can enter, replace a stale socket, and refuse a live one.
- Two servers on two sockets on one machine run at once, each on its own data
  directory.
- `graftwood-bench` gains a scenario that clones through a daemon and a cache,
  so the extra hop's cost is on record, and the proto crate still has no
  transport dependency.

## Open questions

- **TLS library.** `rustls` with the `ring` provider, `rustls` with `aws-lc-rs`,
  or the platform's. The musl static build rules out anything needing a C build
  that does not cross-compile, and the decision belongs in an ADR with a
  measurement of binary size. Not for this spec to pick.
- **Native TLS in the server.** Leaving termination to a proxy is the smaller
  change. A deployment on one machine with no proxy is left with plain HTTP on
  loopback or a socket, which is fine for one machine and not for a network.
  Decide whether that is acceptable when the hosting spec is.
- **Naming a server on a Unix socket.** A working copy records its server as a
  URL, and the daemon compares `origin` to it. A `unix:` server has no URL. The
  options are an `http://localhost/` placeholder plus a socket path in
  configuration, or recording the socket path itself and comparing paths. The
  second is simpler, and the first keeps `gw`'s notion of "the server" one
  thing. This decides how `gw clone` is written for a socket server.
- **How the cache is addressed.** Whether a daemon finds its cache by
  configuration only, or the server advertises the nearest one. This spec says
  configuration. A hosted product may want the second.
- **Cache warming.** A fresh cache is cold, as a fresh daemon was before the
  snapshot boot. Whether the cache boots from a snapshot like the daemon's, or
  from the daemons below it, is deferred until the cold-start cost is measured.
- **More than one remote.** A graftwood repository has one authority, so
  `origin` is the only remote anything uses in this phase. Named remotes are
  there so a second one (a read-only mirror, say) has a place later. If that
  never comes, a single `gw server set URL` is simpler; the name costs one
  word.
- **Whether the server's bounds are per route class.** One bound is simplest.
  Separate bounds for reads and writes protect `Land` from a clone burst better,
  at the cost of two numbers to tune.
