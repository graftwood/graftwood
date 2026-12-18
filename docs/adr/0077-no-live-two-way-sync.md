# 0077: No live two-way sync in Phase 10

Status: Accepted. Roadmap: 10.24.

## Decision

- **Phase 10 provides one-way import and one-way export, run explicitly.** `gw import` reads a git repository into graftwood; `gw export` writes graftwood history into a git repository. Neither keeps a mirror.
- **There is no continuous two-way sync.** No component watches a git remote or a graftwood ref and copies changes in either direction.
- **If a mirror is wanted later, it gets its own phase and its own decisions:** loop prevention, deletion and force-push propagation, conflict resolution, which side owns refs and tags, permissions in both directions, and scheduling. None of those is needed for a migration, which is what Phase 10 is for.

## Why

A live mirror is a distributed-systems problem, not a translation problem: each commit would arrive as an external event, the two histories would diverge, and the mapping would have to decide what a force-push or a tag deletion means on the other side. Building that inside a migration phase would either be half-done or hold the migration back. The import/export pair is enough to move a repository and to keep exporting while a team runs both systems for a while, which is the cut-over pattern the migration guide describes.

## Consequences

- A team that wants a temporary bridge runs `gw import` and then `gw export` (or the reverse) on a schedule, accepting that it is a batch operation with a visible delay and no automatic conflict handling.
- No new tasks are added to Phase 10 for sync; a future phase can reuse the mapping and `CanReadAll`.
- The migration guide (10.23) says a mirror is out of scope and gives the batch pattern.

## What a future mirror would need

- **Loop prevention.** Every imported commit already has a mapping (ADR 0068); a mirror must not import an export as new work, and must ignore its own writes on both sides.
- **Deletion and force-push policy.** Neither side has tombstones today: import reports a rewritten ref and leaves the graftwood ref alone (10.10), and export refuses a target branch that did not come from this history (10.18). A mirror has to decide, not just report.
- **Conflict policy.** The two histories can diverge; merging them needs a merge strategy on the graftwood side and a conflict report on the git side, not an automatic overwrite.
- **Ownership.** Which side owns refs, tags and the release branches must be fixed per deployment, or both sides will move the same ref.
- **Scheduling and visibility.** Retries, backoff, a cursor per direction and metrics for lag are all part of a mirror and none of them is part of a batch import.
- **Permissions.** A mirror needs read everywhere and write where it lands on both sides; the batch commands ask for less (ADR 0075).

None of that belongs in a migration. A future phase can build on the mapping and the commands, but should do so deliberately.

## Open

- Whether a future phase builds a mirror, a one-way publisher, or nothing at all.
