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
