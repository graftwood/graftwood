# 0044: The daemon tier

Status: Proposed. Roadmap: 6.5 and 6.6. Chosen by Claude while building Phase 6, awaiting confirmation.

## Decision
- **One daemon per node, listening on a unix socket (and optionally TCP on loopback),** that every job on the node connects to. It speaks the same object-read protocol as the server and cache (ADR 0042), so a client needs no special code to use it.
- **The disk is the store.** Trees and blobs are kept on disk in a directory (`store.dir`, bounded by `store.disk_mb`) using the client's `DiskCache` (ADR 0030): verified against their IDs on every read, written atomically, evicted least recently used, and safe for several processes sharing a directory. Changesets, root-tree answers and notes of absence are small and stay in memory (`store.memory_mb`, the segmented LRU of ADR 0043). What the daemon fetched is therefore still there after it restarts, and a node can serve its jobs through a cache outage.
- **Objects are shared across repositories on the node.** Content addressing means an ID names the same bytes whichever repository it was fetched for, so one copy serves every job. The consequence is that a daemon will answer for a hash it holds without asking the tier above whether this client may read it in this repository. Until permissions exist (open item in ROADMAP) a hash is the capability, as it is on the cache. When per-directory permissions arrive, daemons must either partition by repository or check upstream, and this ADR must be revisited.
- **The daemon talks only to a cache,** enforced on every connection (ADR 0042), and starts when the cache is down, like the cache does when the server is down.
