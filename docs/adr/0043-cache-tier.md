# 0043: The cache tier

Status: Proposed. Roadmap: 6.2 to 6.4. Chosen by Claude while building Phase 6, awaiting confirmation.

## Decision
- **A read-through cache of immutable objects, in memory.** The cache answers from memory, and on a miss asks the server once, checks the answer against the ID it asked for, remembers it, and returns it. It keeps changesets, trees, blob storage frames and the changeset-to-root-tree mapping, the last as a plain 32-byte answer.
- **Blobs are kept as their storage frames,** exactly as the server sends them, so a hit is a copy of bytes with no recompression or decoding.
- **Absence is remembered briefly.** "No such object" is cached for a few seconds (default 5), because a client asking for a bad ID repeatedly would otherwise reach the server every time. It is not remembered long, since an object can be uploaded after it was asked for.
- **A cache starts without its server.** Being unable to reach the upstream at startup is a warning, not a failure: the cache comes up, serves what it has, answers misses with "unavailable" and connects when it can. Being the wrong tier is never tolerated (ADR 0042). The health endpoint reports well whenever the process is, not only when the server is reachable, because a cache that cannot reach the server is still useful and must not be restarted for it.
- **Configuration is a TOML file plus environment**, as for the server (ADR 0022): `listen`, `tls`, `upstream` (the server's address, CA, connection limit, attempts), `store.memory_mb`, `store.absent_ttl_secs`, `limits`, `health` and `log`. The token clients must present is `GRAFTWOOD_TOKEN`, and the one this tier presents upstream is `GRAFTWOOD_UPSTREAM_TOKEN`. The same rule applies about being reachable from the network: it needs TLS and a token, or an explicit `allow_insecure`.
- **The cache and daemon binaries are one program,** `graftwood_tier::process::main(role)`, so they start, configure, log, serve health checks and stop the same way. Role decides the neighbour a tier may have and what it stores.

## Consequences
- Memory use is bounded by `store.memory_mb`. Until task 6.4 the store only admits objects while there is room, and objects larger than a quarter of the bound are served but never kept.

## Many clients wanting the same thing (task 6.3)
- **Requests for one object are one request.** If many clients ask a cache for an object it does not have, one asks the server and the rest wait for that answer. This is true whether the object exists or not, and a failure is shared too, in the same terms (an outage is "try again" for everyone who waited).
- **A surge is limited, not queued.** At most `upstream.max_in_flight` (default 256) different fetches from the server may be under way at once, and beyond that a request is refused as unavailable straight away. The upstream connections are a second bound (`upstream.max_connections`, default 16), so the server never sees more concurrent requests from one cache than that. Unbounded queueing would turn a surge into thousands of waiting threads and, when the server recovers, a flood.
- **Seen from the server,** a cache restart with a thousand daemons asking for the same objects costs one request per distinct object.

## Eviction and memory bounds (task 6.4)
- **Segmented LRU.** New objects enter a probation segment, and one asked for again moves to a protected segment (at most 80% of the store; its overflow returns to probation). Room is made from probation first, oldest first. An object wanted often therefore survives a long scan of objects each wanted once, which a plain LRU would lose.
- **The byte bound is hard.** Each entry costs its content plus a fixed overhead, no insertion leaves the store above `store.memory_mb`, and an object over a quarter of the store is served but not kept. Notes of absence cost only the overhead and never earn protection.
- **Observable.** The store reports bytes, entries, evictions, evicted bytes and rejected objects, for the metrics of task 6.7.
