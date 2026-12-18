# 0061: Load generator and benchmarks

Status: Proposed. Roadmap: 8.9. Chosen by Claude while building Phase 8, awaiting confirmation.

## Context

The design has three numbers to meet (from the Scion write-up): about 30,000 merged changes a day, about 25 million CI checkouts a day, and a cache hit rate above 99% at every tier. Without a way to measure them, performance is an opinion, and a change that halves landing speed looks the same as one that does not.

## Decision

`graftwood-bench` builds the real fleet in one process, on durable stores (SQLite and a blob directory under a temporary directory), over loopback: a server, a cache, and one daemon per simulated node. It drives it through the public client library, as jobs do, in three scenarios:

- **merge**: N writers each upload, create and land changesets on `main` for a fixed time, on different paths. It reports landings per second, the latency of each (p50, p95, p99, max), and how many were rebased or retried.
- **checkout**: full checkouts through a daemon into a new directory with a new client cache each time (so the daemon is what is fast): one cold, a few warm for latency, then many at once for throughput, with the number of daemons the target would need.
- **hit-rate**: a CI-like run of checkouts spread over the nodes, with a new revision landing now and then, after every node has checked out once, reading the tiers' own counters.

Each number is compared with its target, as JSON (`--json`) or a table, and the exit code says whether the targets were met. The cache is reported against a ceiling, not the 99%: a cache sees an object the first time any node wants it, and every other node after that, so with N nodes it can answer at most (N−1)/N of the requests for new objects, and 99% needs 100 nodes. The daemon, which serves its own node's repeat requests, is held to 99%.

A small version runs in `cargo test` to keep the harness working. The numbers worth reading come from a release build; `docs/benchmarks.md` says how to run it and how to read the results.

## Consequences

- It measures one machine, not a deployment: it shows headroom against each target and regressions between commits. Sizing a fleet needs the same run on the deployment's hardware.
- Loopback and one process hide network latency and the bandwidth of a real regional cache.
- The first run found that landing throughput falls as writers are added, and that a checkout of a few thousand files is dominated by the client's own writes (`docs/benchmarks.md`, roadmap D.4 and D.5).
