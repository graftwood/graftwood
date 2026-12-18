# 0058: Hermetic simulation of the fleet and the store

Status: Proposed. Roadmap: 8.7. Chosen by Claude while building Phase 8, awaiting confirmation.

## Context

Unit tests check what someone thought of. The failures that matter in a distributed system are combinations nobody thought of: a server restarting while a cache is cold, a lost acknowledgement just before a retry, a landing that loses a race to itself. Scion is described as tested with hermetic simulations of infrastructure and source-control interactions.

## Decision

Two seeded, model-based simulations. A seeded generator makes every choice, so a failing run is reproduced by its seed (`GW_SIM_SEED=n`), and a run with the same seed makes the same choices and the same trace (a test checks this). They are hermetic: everything runs in this process, on loopback or in memory, with no outside service.

- **The store** (`crates/server/src/simulation.rs`) drives the real write path (upload, create, land, rebase) on a metadata store that fails on demand: before a write, after one has committed (the lost acknowledgement), on trees and ref swaps, and with swaps lost to a rival. Callers retry as real ones do. It checks that every operation eventually succeeds, `main` ends holding exactly the model's files, the ref log is an unbroken chain of moves forward, and the integrity checker (ADR 0056), with every blob read and every root tree rebuilt, finds nothing wrong.
- **The fleet** (`crates/tier/tests/simulation.rs`) runs a server, a cache and a daemon, drives writes and reads through every tier, and stops and restarts the server, the cache (empty) and the daemon, and makes the server refuse requests. It checks that a read through any tier returns exactly the model's bytes or an error and never other bytes, that every read succeeds when everything is up, that a refused write leaves `main` where it was, that `main` only moves forward, and that the ref log records exactly the tips that landed.

The model is kept from what the test asked for and never from what the system answered. It does not look inside the system.

## Consequences

- The first run found a real bug (ADR 0059): deleting the last file of a directory conflicted with adding another file in it. That is the point of the exercise.
- The fleet simulation takes a few seconds per seed (real sockets); `GW_SIM_SEEDS` controls how many run, 12 by default. The store simulation takes well under a second for 40.
- Time is real, not simulated, so a timing bug that needs a particular interleaving of threads is not found by a seed alone. That is what the existing concurrency tests (the 16 landers, the thundering herd) are for.
