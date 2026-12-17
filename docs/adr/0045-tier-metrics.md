# 0045: Tier metrics and the hit-rate target

Status: Proposed. Roadmap: 6.7. Chosen by Claude while building Phase 6, awaiting confirmation.

## Decision
- **Hit rate is the share of object requests a tier answered without asking the tier above:** (remembered objects + remembered absences + requests that waited on a fetch already under way) divided by that plus the fetches actually made upstream. A request refused for load is neither. A tier nobody has asked reports 1.0.
- **Coalesced requests count as hits.** They cost the tier above nothing, which is what the target is for. The number of fetches made upstream is also exposed on its own, so the server-side effect can be read directly.
- **`GET /metrics` on the health listener** returns the Prometheus text format, labelled by `tier`: the counters above, `graftwood_hit_rate`, fetches in flight, store size and limit, evictions and rejections (memory, and disk for a daemon, with damaged files found), and for a daemon warm start rounds, paused rounds, trees and blobs warmed and snapshots written. The server's own health listener is unchanged and does not serve `/metrics`.
- **The target is above 99% at every tier under a realistic load, and is tested:** `crates/tier/tests/hitrate.rs` drives 450 jobs reading one revision through a daemon and a cache and asserts both exceed 99% while the server answers each object once. A cold tier shows 0% and recovers, which is the signal an operator should see after a restart.
- **A hit rate is a property of the workload, not the code.** The test pins the mechanism (one fetch per object however many ask); the real number depends on how many nodes share a cache and how often revisions turn over.
