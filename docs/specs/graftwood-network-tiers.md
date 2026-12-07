# Graftwood network tiers

- **Status:** Draft
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#uniform-rpcs-and-strict-tiering)
- **Related:** [`graftwood-client-daemon.md`](graftwood-client-daemon.md),
  [`graftwood-api.md`](graftwood-api.md),
  [`graftwood-hosting.md`](graftwood-hosting.md) (a draft; identity and access)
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
4. **A cache must not become a place credentials pass through.** If every call
   went through the cache, a compromised one would see every caller's token. The
   [hosting spec](graftwood-hosting.md) therefore keeps it out of that path, and
   this spec follows: a cache is only sent object reads.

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
- Keep strict tiering for object reads across the new tier: a client calls the
  daemon, the daemon calls the cache, the cache calls the server, and each bounds
  its upstream concurrency.
- Make the server shed load with `Unavailable` instead of queueing without
  bound.
- Let the server and the cache listen on a Unix socket as well as TCP.
- Let a person set the upstream once, as the one remote, the way `git remote
  add origin` does, and never name it again.
- Keep the topology invisible to a client: nothing a client does changes
  because a cache exists.

## Non-goals

- **A new protocol.** The transport stays HTTP with JSON payloads. gRPC and a
  framed protocol are rejected below.
- **Server-side TLS termination.** This phase adds TLS to the clients. A server
  and a cache terminate TLS behind a reverse proxy or a load balancer, which
  every deployment of one already has; see [Transport](#transport).
- **Authentication.** Who may call is the question of the
  [hosting spec](graftwood-hosting.md), a draft that is not part of this phase. Nothing here depends on an answer, and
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
                              │ object reads         │ everything else
                              ▼                      │
                        graftwood-cache              │
                        (per region; optional)       │
                              │ cache misses         │
                              ▼                      ▼
                        graftwood-server (one per repository)
```

The cache is optional. A daemon has two URLs: `--upstream`, the server, and an
optional `--cache`. With a cache, the daemon sends the two object reads,
`GetObjects` and `HasObjects`, to it, and every other call, writes and mutable
queries included, straight to the server. A cache's `--upstream` is the server.
Each is a URL, so the topology is configuration: a daemon with no `--cache` is
the phase 5 arrangement, unchanged.

The split keeps the cache out of the credential path. It never receives a token
that can write or land, which the [hosting spec](graftwood-hosting.md) spells out
and gives it a narrower credential for. It amends the architecture's rule that a
tier calls only the one above it: for object reads the daemon's next tier is the
cache, and for everything else it is the server. The stampede protection for the
rest is the server's own load shedding below, which is enough because those calls
are small. The object reads are the load that matters, and they keep strict
tiering.

A cache's upstream is always the server, never another cache. One regional tier
is what the architecture describes and what strict tiering bounds; a chain of
caches would add latency and a second place for a stampede to start.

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
  A CA file **replaces** the platform roots for that connection, so a private
  server cannot be impersonated by a certificate from a public CA. There is no
  option to skip verification.
- The TLS library is a dependency decision for the plan and an ADR. It must be
  pure Rust or ship its own build, so the static musl packages stay static, and
  it must not reach `graftwood-proto`, which CI keeps free of transports.
- The server and the cache listen on plain HTTP. Their TLS is terminated in
  front of them, by a reverse proxy, by a load balancer, or by the platform. They
  bind to loopback or a Unix socket by default, and a server told to listen on a
  non-loopback TCP address says on startup that the connection is not encrypted.
  They speak no TLS even to the hosting spec's gateway: that link is a Unix socket
  or loopback inside one trust boundary, or mutual TLS supplied by a sidecar or a
  service mesh.
- Objects are verified against their ids at every hop, so a hostile network
  cannot substitute a blob. TLS protects what verification cannot: the refs, the
  log, and the contents of every request from being read or changed on the way.

### The cache

`graftwood-cache` is a new crate and binary, `crates/graftwood-cache`,
`publish = false`. It serves the two object routes on `--listen`, and asks one
`--upstream`, the server, for what it does not hold.

- **`GetObjects` (`POST /v1/objects`).** Answer what the cache holds, ask the
  upstream for the rest in one request, verify every received object against its
  id, keep it, and return it. Concurrent requests for the same missing object
  share one upstream fetch.
- **`HasObjects`** is answered from the cache where it can be, and by the
  upstream otherwise. A cache never says an object is missing unless the
  upstream did.
- **Every other route is refused** with a `404`. A daemon never sends one, and a
  cache that forwarded them would become a place credentials and mutable data
  pass through. It holds no refs, no log, and no derived data.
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

### Which calls go where

A daemon with a `--cache` sends `GetObjects` and `HasObjects` to it and everything
else to its `--upstream`. The rest of the contract is the daemon's today.

- `DaemonInfo.upstream` is the server, with or without a cache, so `gw`'s check
  that a daemon fronts the working copy's server is unchanged and no field is
  added to the protocol.
- A cache that answers `Unavailable`, or cannot be reached, is retried with
  backoff. The daemon does not fetch the objects from the server instead, since
  the object reads are what a regional cache exists to absorb.
- A cache refuses any route but the two above, so a daemon that sent it a write
  by mistake would learn at once, and the cache would never hold the request.

### Load shedding in the server

The server bounds the work it accepts, so the last tier fails as the others do.

- `--max-in-flight` (default 256): requests being served at once.
- `--max-queued` (default 64): requests waiting for one of those. A request that
  cannot be queued is answered `503` with the `Unavailable` error body, as the
  daemon answers it. The client's backoff decides when to retry; a
  `Retry-After` header is not part of this phase.
- `--max-connections` (default 1024) bounds open connections, and a connection
  that has not sent its request headers in ten seconds, or stalls for thirty
  while sending a body, is closed. Without these a client that opens many slow
  connections holds the server's file descriptors and never reaches the request
  bound that sheds load.
- The in-flight bound counts requests. Reads and writes share it, so a
  flood of clones cannot starve a `Land`, and `Land` is counted when it starts,
  not when it takes the repository's write lock.
- `GET /healthz` and `GET /v1/version` are never shed. A health
  check that fails under load makes a busy server look dead.

A shed request has done nothing: the server answers before it reads the body. But
`Unavailable` has a second cause, an upstream that cannot be reached, and a tier
that loses its upstream after forwarding a `Land` cannot say whether it ran. So the
`Unavailable` body gains a field, `processed`, which a tier sets to `false` only
when it refused the request before forwarding it. A client retries as follows.

- A **read** is retried on any `Unavailable`.
- A **write** is retried only when `processed` is `false`. Otherwise it asks the
  server what happened (`ResolveRef`, `GetChangesets`) before deciding, since a
  repeated `UpdateRef` that already succeeded would otherwise report a conflict
  with itself.

A client that talks to the server directly does not retry `Unavailable` today;
only a client going through a daemon does. Once the server sheds, that is a
gap: a busy server would fail a `gw commit` that a short wait would have
completed. A direct client retries with the same backoff policy as one going
through a daemon, under the rules above.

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
  machine. How `gw` compares one with a daemon's `upstream` is an open question
  below.

The socket is what makes several servers on one machine cheap: each repository
gets `/run/graftwood/<name>.sock` and no port. For a single user it also makes
the directory's permissions the access control, as it is for the daemon.

### Setting the upstream once

Today a working copy remembers the server it was cloned from, in `.gw/state`,
and commands inside it use that. Everything else needs `--server` or
`GRAFTWOOD_SERVER` on every call, or silently talks to `http://127.0.0.1:7878`.
A server that moves cannot be changed without a new clone. This section makes
the upstream something you set once.

**One remote.** A Graftwood repository has one authority, so there is one
remote and it has no name: a URL.

```sh
gw remote                 # prints the URL, or says none is set
gw remote set URL         # sets it, or replaces it
gw remote check           # asks the server for its version and protocol
```

- `gw remote set` does not contact the server; `gw remote check` does, and
  prints what `gw version` does today.
- A URL that carries a user name or password is refused, so a secret never lands
  in a config file. How a client proves who it is belongs to the hosting spec.

**Where it lives, and which wins.** The remote is stored where it is set.

| Scope | File | Set with |
| --- | --- | --- |
| a working copy | `.gw/config` | `gw remote set` run inside it |
| the user | `$XDG_CONFIG_HOME/graftwood/config`, or `~/.config/graftwood/config` | `gw remote set --user` |

`gw` resolves the server for a command in this order, and the first that is set
wins:

1. `--server URL`;
2. `GRAFTWOOD_SERVER`;
3. the working copy's remote, for a command run inside one;
4. the user's remote;
5. `http://127.0.0.1:7878`, as today.

A command inside a working copy that finds no remote in `.gw/config` reads the
server recorded in `.gw/state`, so every working copy made before this phase
keeps working, and the first command that writes the working copy's state also
writes the remote to `.gw/config`. `.gw/config` is never rewritten by a command
other than `gw remote`.

**Cloning.** `gw clone` records the server it cloned from as the working copy's
remote, and accepts one as an argument:

```sh
gw clone https://graftwood.example.com/acme ./acme   # records the remote
gw clone ./acme                                      # uses the user's remote
```

A person who has set the user's remote once types neither `--server` nor the
URL again.

**The daemon and the cache.** The daemon's `--upstream` is a URL, and with
neither it, `GRAFTWOOD_SERVER`, nor a value in a config file, the daemon uses
the user's remote. A daemon and a `gw` run by one person therefore share one
setting. The daemon reads the user's config only, never a working copy's, since
one daemon serves many. A cache takes `--upstream` only, as a cache is a
regional service, not a user's, and the daemon's `--cache` is always explicit.

**A working copy's config is input.** `.gw/config` can come from an archive or a
copied directory, so a credential is sent only to the origin it was issued for,
and `gw` confirms the working copy's base changeset exists on the server before it
uploads a blob, as the security spec requires.

**Moving a server.** `gw remote set` in a working copy changes its remote and
nothing else; the changesets and objects are content-addressed and the same
wherever they are served. A working copy whose server now answers a
*different* repository is caught by the first command that talks to it: the
working copy's base changeset is not in the new server's log, and `gw` stops
with an error that names both URLs and writes nothing.

### Errors and the protocol version

`Unavailable` is the one existing error that grows a use: the server and the
cache now answer it. The one addition to the protocol is the optional
`processed` field on `Unavailable`, a minor bump that an older client ignores, and
`IncompatibleProtocol` works as it does today. A
cache answers `IncompatibleProtocol` itself for a version it cannot serve.

## Security

Who may be hostile, what this phase requires because of it, and what it accepts
for now are in [`graftwood-network-security.md`](graftwood-network-security.md).
In short: nothing listens for other machines or sends plain text across a network
without a flag that says so; a socket's peer is checked as well as its directory;
a tree from a server is untrusted input; a credential goes only to the origin that
issued it; and the daemon's trust domain is one OS user. The invariants and
acceptance criteria below carry each.

## Invariants and constraints

- **Strict tiering for object reads.** A client calls the daemon, the daemon calls
  its cache if it has one, and the cache calls the server. No tier skips another
  or calls one below it.
- **A cache is only sent object reads.** Writes, refs, the log, derived data, and
  every credential that can write go from the daemon to the server.
- **Mutable data is never cached, and never reaches a cache.** The log, refs,
  derived data, and every write go to the server on every request.
- **Objects are verified at every hop.** A cache stores and returns only objects
  that hash to their ids.
- **A cache is disposable.** Stopping it empties it, and nothing is lost.
- **No cache, no difference.** With no cache and no TLS, every command's
  behavior and output are what they are before this phase.
- **A write is retried only when it is known not to have run.** `Unavailable`
  with `processed: false` did nothing; any other `Unavailable` on a write is
  settled by asking the server.
- **No bypass.** A saturated tier is retried, never gone around. A daemon
  that gets `Unavailable` from its cache does not fall back to the server.
- **Certificates are always verified.** There is no flag to turn it off.
- **No silent exposure.** Nothing listens for other machines, and nothing sends
  a request in plain text across a network, without a flag that says so.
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
- A daemon with a `--cache` sends `GetObjects` and `HasObjects` to the cache and
  every other call to the server, shown by a test that records the requests each
  one receives, and the cache refuses every other route with a `404`.
- `gw` through a daemon with a cache goes through that daemon, which reports the
  server as its `upstream`, and a daemon whose `upstream` is another server is
  skipped, as today.
- After `gw remote set --user URL`, `gw log`, `gw clone`, and a daemon
  started with no `--upstream` all use `URL` with no other setting.
- `gw remote set` in a working copy moves it to a new server that holds the
  same history, and `gw commit` then lands there. Moving it to a server with a
  different history stops with an error naming both URLs, and changes nothing.
- A working copy made before this phase, with a server only in `.gw/state`, keeps
  working, and gains a remote in `.gw/config` on its next state write.
- `gw remote set` with a URL carrying a password fails and writes nothing, and
  the precedence order above is pinned by a test for each pair of neighbours.
- A cache at its `--upstream-concurrency` bound answers `Unavailable`, and the
  daemon retries the cache, never the server.
- A server past `--max-in-flight` and `--max-queued` answers `Unavailable`,
  `GET /healthz` still answers, and a shed `UpdateRef` changed nothing.
- A `Land` whose upstream connection is dropped after it was forwarded is not
  repeated blindly: the client asks the server, and the change lands once. A
  request shed before forwarding is retried and lands once.
- A server with `--max-connections` open slow connections, none sending a header,
  closes them by the timeout and still answers `GET /healthz` and a normal request.
- A connection with `--ca-file` set refuses a certificate from a public CA that the
  file does not name.
- A working copy whose `.gw/config` names another host sends that host no token
  and no blob, only the base-changeset question, and stops if it is not known.
- A `gw` talking to a server directly retries an `Unavailable` and succeeds when
  the server recovers within its attempts.
- A burst of concurrent clones does not delay a `Land` past a stated bound, in
  a test with a measured budget.
- A server or cache told to listen on a non-loopback TCP address exits with an
  error unless given `--allow-remote-clients`; `gw` and the daemon refuse a
  non-loopback `http://` URL unless given `--allow-insecure-http`.
- A process of another user that can reach a socket is refused on accept, and
  `gw` does not use a daemon whose peer is another user.
- A tree with a `..`, absolute, or `.gw` path, or one that writes through an
  escaping symlink, is refused by `clone` and by `update`, and writes nothing.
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
  URL, and `gw` compares it with the daemon's `upstream`. A `unix:` server has no
  URL. The
  options are an `http://localhost/` placeholder plus a socket path in
  configuration, or recording the socket path itself and comparing paths. The
  second is simpler, and the first keeps `gw`'s notion of "the server" one
  thing. This decides how `gw clone` is written for a socket server.
- **How the cache is addressed.** A daemon finds its cache by `--cache`
  configuration only, or the server could advertise the nearest one. This spec
  says configuration. A hosted product may want the second.
- **Cache warming.** A fresh cache is cold, as a fresh daemon was before the
  snapshot boot. Whether the cache boots from a snapshot like the daemon's, or
  from the daemons below it, is deferred until the cold-start cost is measured.
- **Whether the server's bounds are per route class.** One bound is simplest.
  Separate bounds for reads and writes protect `Land` from a clone burst better,
  at the cost of two numbers to tune.
