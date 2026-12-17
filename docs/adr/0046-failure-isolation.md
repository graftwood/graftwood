# 0046: Failure domains and how they are kept apart

Status: Proposed. Roadmap: 6.8 and 6.9. Chosen by Claude while building Phase 6, awaiting confirmation.

## Decision
- **Isolation comes from structure, and is tested rather than asserted.** A daemon has no way to reach the server: its upstream must announce itself as a cache, and a cache's as a server, checked on every connection (ADR 0042). So a cache outage cannot be answered by daemons "going round" to the server, whatever their configuration says.
- **An outage costs the tier above nothing.** `crates/tier/tests/isolation.rs` runs a server, a cache and eight daemons with jobs hammering them, stops the cache, and asserts that not one extra request reached the server. Daemons with the revision on disk keep serving it; cold ones answer "unavailable" quickly, which a client treats as retryable.
- **A cold restart costs the server one request per object, not one per job.** With the cache restarted empty while every node's jobs are retrying against it, request coalescing and the in-flight and connection limits (ADR 0043) keep the server's load to the number of distinct objects (the test allows twice that for races) and its concurrency to the cache's connection limit. A writer using the server directly throughout is never held up.
- **Failures are reported as what they are.** A tier whose upstream is down answers "unavailable" and stays healthy itself (its health endpoint does not depend on the tier above), so an orchestrator does not restart a whole layer because the layer above it failed.

## Clients read through the tiers and fall back (task 6.9)
- **A client has an ordered list of read sources: daemon, cache, server.** The daemon is `daemon` / `GW_DAEMON`, or found at `$XDG_RUNTIME_DIR/graftwood/daemon.sock` or `/run/graftwood/daemon.sock` when that file exists; the cache is `cache_tier` / `GW_CACHE_TIER`; the server is always last and always required. Configuration problems in a tier's address are reported by name.
- **Only immutable object reads go through tiers** (trees, blobs, root trees: everything `Remote` fetches). Writes, refs, history and the rest go to the server, because tiers refuse them (ADR 0042).
- **Fall back on any failure of a tier, not only an outage.** A tier that cannot be reached, answers "unavailable", or sends data that fails verification against its ID is passed over and the next one is asked. A tier that has just failed is left alone for five seconds, so a dead daemon costs one failed connection rather than one per object, and is tried again afterwards so the client moves back inward by itself. The server is always tried, even while it is cooling down, and when every tier is cooling down all are tried.
- **"No such object" is confirmed outward.** A tier's note of absence can be stale (ADR 0043), so a tier answering "none" is checked with the next, and the final answer is "none" only if every tier said so. If one tier said "none" and another could not be reached, the answer is the error, never absence.
- **Nothing a tier sends is trusted beyond its ID.** The one answer a client cannot check is a changeset's root tree, which is not derivable from the changeset ID alone; tiers are in the operator's trust domain, as the server is.
- **One credential.** The client presents its single token to every tier, as tiers authenticate clients the same way the server does.
