# 0063: The Phase 8 exit test and the soak

Status: Proposed. Roadmap: Phase 8 exit criteria. Chosen by Claude while building Phase 8, awaiting confirmation.

## Context

Phase 8's exit criteria are "soak, simulation and fault-injection suites pass, and a restore from backup is rehearsed". Simulation (ADR 0058), fault injection (the store simulation's failing store) and a rehearsed restore (ADR 0057) came with their tasks. A soak did not: nothing ran the whole fleet for long enough to see what only time shows (a leak, a slow degradation, a descriptor that is never closed).

## Decision

`graftwood-bench soak` runs the fleet from ADR 0061 under steady mixed load, writers landing changes with a short pause and readers checking out the tip through the daemons, and reports what changed with time. It passes only if:

- no operation failed;
- the p95 landing latency in the last quarter is not more than four times that of the first (floored at 50 ms, so a quiet start does not make noise look like a trend);
- resident memory at the end is not more than a third (plus 64 MB) above what it was half way through, and open descriptors have not grown by more than 64: growth in the second half, after caches have filled, is what a leak looks like.

The bounds are loose on purpose. They exist to catch a leak or a slowdown, not a slow machine, and a stricter test that fails on a loaded CI runner teaches people to ignore it.

The exit test (`crates/bench/tests/phase8_exit.rs`) soaks a fleet for twelve seconds on every build, takes a backup of the live data half way through, and afterwards requires that the live repository passes the integrity checker with every blob read and every root tree rebuilt; that the backup restores into an empty place; that the restored repository passes the same check; and that it is an earlier state of the live one. `.github/workflows/soak.yml` runs the same soak for half an hour weekly.

## Consequences

- A backup is tested where it matters: taken under write load, not in a quiet moment.
- The soak measures one process holding the whole fleet, so memory is the fleet's total, and it does not see a leak that needs hours or a particular failure. The weekly run is for that.
- The first run showed the soak stable (no growth in memory or descriptors in 40 seconds) and landing p95 steady at about 1.8 s with four writers on this laptop, which is the contention behaviour roadmap D.4 is about, not drift.
