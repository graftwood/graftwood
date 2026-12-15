# 0019: The lifecycle of unlanded changesets

Status: Proposed. Roadmap: 3.7. Chosen by Claude while building Phase 3, awaiting confirmation.

## Decision
Refs are only `main` and `release/*`, so all in-flight work is held in changesets that no ref points at.

- **Landed** means a ref can reach the changeset: it is a ref's value or an ancestor of one. **Unlanded** is everything else.
- **Unlanded work is first-class.** It can be read, diffed, merged, rebased and landed by its ID, exactly like landed work. Nothing about it is second-class except that nothing points at it.
- **It is visible.** `is_landed` answers for one changeset, and `list_unlanded` lists them in creation order, a bounded number of log entries per call so a huge repository cannot stall a request.
- **Superseded originals count as unlanded.** Landing rebases work onto the current head and lands the copy (ADR 0018), so the original is unreachable from the ref even though its work is on it. That is intended: it is exactly the leftover that cleanup should be able to find.
- **Retention.** Unlanded changesets are kept until cleanup removes them, and cleanup is not part of this phase. The planned policy is: remove an unlanded changeset once it is older than a retention window (the default will be several days) and nothing reachable from a ref or from a newer unlanded changeset depends on it.
- **No pinning by refs.** Work that must outlive the window is landed, or kept on a `release/*` ref. Per-change refs are not added back, since their number is the problem the design avoids.

## Why
Agents produce changesets in volume, and most of them are abandoned or superseded. Giving each one a ref would put a global, agreed-upon structure on every piece of speculative work, which is the scaling problem Scion avoids. Treating them as ordinary, unreferenced objects keeps writes cheap and lock-free and moves the question of "what can be thrown away" to a background cleanup that can take its time.

## Consequences
- Cleanup needs two things the stores do not have yet: an arrival time for each changeset, so that "older than the window" is meaningful (a changeset's own timestamp is the client's and not trustworthy for this), and a way to delete changesets, trees and blobs safely. Both belong to task 8.4, and this phase deliberately stops short of them. Until then unlanded changesets simply accumulate.
- `list_unlanded` checks reachability changeset by changeset, which is fine for administration and for tests but is not the way cleanup will do it at scale. Cleanup will compute reachability once, in bulk, from the refs.
- A changeset that is unlanded now can become landed later (when something lands that descends from it), and the answer is always relative to the refs at the moment of asking.

## Open
The length of the retention window, and whether a client can ask for a longer one for a specific changeset, are policy questions for when cleanup is built.
