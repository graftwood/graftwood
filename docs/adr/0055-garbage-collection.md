# 0055: Garbage collection

Status: Accepted. Roadmap: 8.4. Proposed while building Phase 8 and accepted after review.

## Context

There are no packfiles, so there is nothing to repack, but orphans still accumulate: blobs uploaded and never used, and the changesets, trees and blobs of work that was created and never landed (an abandoned agent session, a CI job that retried). Everything is content-addressed and several things share objects, so deleting by "who made it" would delete live data.

## Decision

`graftwood-server gc REPO` is a mark-and-sweep, safe to run while serving:

- **Roots are every ref now and every value any ref has ever had.** The ref update log is an audit trail that webhooks replay (ADR 0050), so landed history is never collected, even when its release branch is deleted. What is collected is only work that never landed.
- **An unlanded changeset is removed when it is older than `gc.unlanded_retention_days` (14) and nothing younger builds on it.** Age is when the server first stored it, not the author's timestamp, which a client chooses (an imported commit may be years old). It is removed with its derived data. Log positions are never reused afterwards, so a consumer reading by position cannot skip a changeset.
- **Live trees and blobs are found by walking the root tree of every changeset that remains.** A tree or blob not found, and not written within `gc.grace_hours` (24), is removed. Storing an object that exists renews its time, so a client that re-uploads what it is about to use cannot lose it. The grace period must exceed a run, and is what protects work created while the run is in progress.
- **It fails safe.** A ref or child naming a changeset that is not in the log, a missing tree, or more live objects than `gc.max_marked` (10 million by default, each held in memory as an ID, so the mark set costs about 400 MB; raise it deliberately when the live set is larger and the memory is available) stops the run before anything is deleted. `--dry-run` reports exactly what a run would remove.
- Placements (ADR 0048) for removed objects are left: they are harmless and a re-upload records them again.

SQLite gains `created_at` on changesets, `touched_at` on trees and a `log_seq` high-water mark (schema 7); existing rows count as new, so the first run after an upgrade collects nothing old. Filesystem and in-memory blob stores list and delete. The S3 backend does not yet: `gc` still collects changesets and trees there, reports that blobs were skipped, and leaves them to the bucket's lifecycle rules.

## Consequences

- Because the roots include every value any ref has ever had, landed history is never pruned; `gc` reclaims unlanded work and unused uploads only. Pruning old history would need a separate policy and would break the ref log as an audit trail.
- A run costs time and memory in proportion to the live history (it reads every kept changeset's root tree once and each distinct tree once). It is a batch job, run from cron, not a request.
- Nothing recent is ever lost to a race, at the price of keeping garbage for the grace period.
- Work an author wants to keep must be landed (or kept by a ref) within the retention period.
