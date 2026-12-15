# 0024: Skip lists and fast graph queries

Status: Proposed. Roadmap: 4.3 and 4.4. Chosen by Claude while building Phase 4, awaiting confirmation.

## Decision
- **Generation numbers stay where they are**, in the ancestry index (ADR 0012): they are written when a changeset is appended, are needed by every query, and cost nothing to keep.
- **The skip list is a derived type** (`skip-list`, ADR 0023). `skips[k]` of a changeset is its first-parent ancestor `2^k` steps up, and it exists only when the changeset and every one between it and the target have exactly one parent. That makes a jump safe: nothing is hidden on a side branch, and generation falls by exactly one per step, so the generation of every skipped changeset is known.
- **Queries use skip lists where they are stored and walk one step at a time where they are not.** They are always correct, and fast once the type is computed, eagerly (`with_eager::<Skips>()`) or by backfill. A query never computes a skip list itself, so an unindexed history cannot make a query fail or stall.
- **`is_ancestor`** jumps along single-parent runs as far as the target's generation allows and branches only at merges.
- **`merge_bases`** keeps the algorithm of task 3.9 (walk down from both sides, newest first, marking which side reached each changeset). When the changeset being handled has one parent, it jumps down its run to just above the generation of the next-highest changeset still queued. Nothing else can reach the changesets skipped over, so the result is the same, but a long branch costs a logarithmic number of steps.
- **The old walks remain as test oracles.** Property tests compare the fast queries to them on random histories, with and without skip lists present, and with them present for only part of the history.

## Why
Skip lists over merge-free runs give logarithmic jumps on the long, mostly linear histories of a monorepo's main line, and fall back gracefully around merges. A general skip structure over the whole DAG would be larger and harder to get right for no practical gain.

## Consequences
- Skip lists are only as good as their coverage. Backfill them (task 4.2) after deploying.
- First-parent chains are what get skipped. Histories made of many merges see less benefit.
