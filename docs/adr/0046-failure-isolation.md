# 0046: Failure domains and how they are kept apart

Status: Proposed. Roadmap: 6.8 and 6.9. Chosen by Claude while building Phase 6, awaiting confirmation.

## Decision
- **Isolation comes from structure, and is tested rather than asserted.** A daemon has no way to reach the server: its upstream must announce itself as a cache, and a cache's as a server, checked on every connection (ADR 0042). So a cache outage cannot be answered by daemons "going round" to the server, whatever their configuration says.
- **An outage costs the tier above nothing.** `crates/tier/tests/isolation.rs` runs a server, a cache and eight daemons with jobs hammering them, stops the cache, and asserts that not one extra request reached the server. Daemons with the revision on disk keep serving it; cold ones answer "unavailable" quickly, which a client treats as retryable.
- **A cold restart costs the server one request per object, not one per job.** With the cache restarted empty while every node's jobs are retrying against it, request coalescing and the in-flight and connection limits (ADR 0043) keep the server's load to the number of distinct objects (the test allows twice that for races) and its concurrency to the cache's connection limit. A writer using the server directly throughout is never held up.
- **Failures are reported as what they are.** A tier whose upstream is down answers "unavailable" and stays healthy itself (its health endpoint does not depend on the tier above), so an orchestrator does not restart a whole layer because the layer above it failed.
