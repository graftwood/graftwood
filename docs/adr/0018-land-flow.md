# 0018: Landing without a merge queue

Status: Proposed. Roadmap: 3.6. Chosen by Claude while building Phase 3, awaiting confirmation.

## Decision
Work reaches a ref (normally `main`) through one server operation, **land**, with no merge queue and no global lock.

1. Read where the target ref points.
2. Rebase the work onto it (the changeset, or the chain of changesets that the target does not already have). If the work genuinely conflicts with what landed in the meantime, stop and report the conflicts. Nothing is moved.
3. Move the ref with a compare-and-swap that expects the value read in step 1, as a fast-forward.
4. If the swap lost because another landing got in first, start again from step 1 with the new value. Give up after 10 tries and report `Contended`, which is safe to retry.

Landing is idempotent. A rebased changeset is a deterministic function of its inputs (ADR 0016), and a retry rebases against the new head, where the work is already present, and reports `AlreadyLanded`. That covers a retry after a lost acknowledgement, a repeat of the whole call, and landing the original of something whose rebased copy already landed.

The target ref only ever moves forward. History on it is a single line of fast-forwards.

## Why
At agent scale, many changes finish at about the same time, each based on a `main` that has since moved. A merge queue serializes them behind a lock, which becomes the bottleneck the architecture is trying to remove. Optimistic landing does the work (the rebase) outside any lock, and only the final one-row compare-and-swap is serialized. Independent changes (the common case) never block each other for more than a retry, and changes that truly conflict are told so immediately instead of waiting in a queue to fail.

## Consequences
- A losing attempt leaves its rebased changesets in the log as unreferenced work. They are harmless and are the garbage that cleanup (tasks 3.7, 8.4) removes.
- There is no post-merge gate here. Running tests before or after landing is the job of CI and of the hooks in task 7.7. A bad change that lands is undone by a revert, which is just another change.
- Under heavy contention on one hot ref, a landing may report `Contended`. The caller retries, and throughput stays high because each attempt is cheap.

## Open
Whether a stack should land atomically as a unit or changeset by changeset, when a conflict is in its middle, is decided here as "all or nothing at the ref": the ref moves only when the whole stack rebases cleanly. Whether the unlanded part should be offered back to the author is a client question.

A merge changeset has no single base to replay against, so it cannot be rebased. Landing work that contains one succeeds when its first-parent line already sits on the target, which is the case for a merge made against the current head, and is refused with `CannotRebase` when it would have to move. The caller then re-merges against the new head.
