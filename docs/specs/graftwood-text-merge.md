# Graftwood text merge

- **Status:** Draft
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#delivery-phases)
- **Related:** [`graftwood-rebase-landing.md`](graftwood-rebase-landing.md),
  [`graftwood-blame.md`](graftwood-blame.md), [`graftwood-data-model.md`](graftwood-data-model.md)
- **Plan:** [`../plans/graftwood-text-merge.md`](../plans/graftwood-text-merge.md) (to be written once this is accepted)
- **Phase:** 20 of the [delivery phases](graftwood-architecture.md#delivery-phases)

When a rebase finds one file changed on both sides, it can **merge the two versions line by line**
instead of reporting the path as a conflict. Edits to different parts of a file then land together;
edits to the same lines still conflict. No new request is added: `Rebase`, `Revert`, and `Land` get
better, and `gw commit` loses a race less often.

## Problem

[Rebase](graftwood-rebase-landing.md) is file-level: two changesets that touch one file conflict, however
far apart their lines. For agents that is the common case on the files everyone edits (a module's
`mod.rs`, a registry, a changelog), and every such conflict costs a round trip and a fresh attempt
from the agent. The rebase spec left this open "until agents' conflict rates are known". They are now
measurable (`MergeConflict` is a named, counted error), and the rule below changes nothing for a
path that conflicts for any other reason.

## Goals

- A file both sides changed merges cleanly when the changes do not overlap, and the result is
  deterministic: the same inputs give the same blob, so retries and replays agree.
- Everything else behaves as today: a conflict is reported for the whole path, complete, atomic,
  and it creates nothing.
- Cost follows the changed files' size, and is bounded.

## Non-goals

- **Conflict markers and resolution in a working copy.** A path that still conflicts is reported by
  path, as now. Writing `<<<<<<<` into files, and a resolve workflow, are a separate design.
- **Renames, moves, and binary files.** Only a path both sides modified, as a regular or executable
  file, whose three versions are text.
- **Semantic merging.** The merge knows lines, not syntax; two edits that touch different lines but
  break each other still merge. CI is how that is caught, as with git.
- **A new protocol request.** Clients see no change except fewer `MergeConflict` answers.

## Proposed behavior

### Terms

For a change at path `p` while replaying changeset `c` (base `b`) onto `o`, the **base** is the file
at `p` in `b`, **ours** is the file at `p` in `o`, and **theirs** is what the change leaves at `p`.

### When a merge is attempted

A path that [today would conflict](graftwood-rebase-landing.md#rebase) is **merged** instead when all hold:

1. the change is an `Upsert` and the base, ours and theirs are all files (a regular or executable
   file; never a symlink or a directory), so the path was modified on both sides;
2. the three versions are **text**: valid UTF-8 with no NUL byte, each at most 4 MiB and 50,000 lines;
3. ours and theirs have the **same kind** (both regular, or both executable), unless only one side changed
   the kind, in which case the changed kind wins. A kind changed to two different values is a conflict.

Anything else (a delete against a modify, an add against an add of different content, a binary
file, an over-bound file) conflicts exactly as before. An add of an identical file is already
dropped by rule 2 of the rebase.

### The merge

Both sides are diffed against the base by lines (the blame engine's diff, with its edit bound). The
changes are **hunks**: a range of base lines replaced by a list of new lines. Walking the base in
order:

- A hunk from only one side is taken.
- Two hunks, one from each side, that **touch** (they share a base line, or one is an insertion at a
  point inside or at either end of the other's range) **conflict**, unless both replace their range
  with the same lines, in which case that is taken once.
- Two insertions at the same base point with different text conflict: the order is a choice
  graftwood will not make for the author.
- Adjacent hunks that do not touch (a line apart or more) merge.

A final line without a newline is part of its line: a change that adds or removes the final newline is
a change to that line. If every hunk merges, the result is the lines written out, and it is stored as a
blob; the kept change becomes an `Upsert` of that blob with the merged kind. If any hunk conflicts,
the **whole path** conflicts and is reported once, as today.

### Where it applies

- **`Rebase`**, **`Revert`**, and **`Land`** share the replay and so share the rule. A revert merges the
  inverse of a changeset into later edits of the same file: ours is the later file, base is what the
  changeset left, theirs is what it replaced.
- The rebased changeset records which paths were merged, in its metadata as `merged` (a comma list of
  paths in path order, capped at 256 bytes and ended with `...` when cut), next to `rebased-from`. A
  reader of `gw show` can see that the content is not exactly what the author wrote, and why.
- A changeset whose every change was merged to something `o` already has is dropped like any other
  kept-nothing rebase.
- Planning stays a **read** over trees and blobs on the changed paths, plus one blob write per merged
  file, done in the same write group as the changeset, so a failed rebase leaves no blob behind that
  is reachable (unreachable blobs are garbage as always).

### Bounds and errors

- Over-bound or non-text files conflict as before; no new error variant is needed. The reason a path
  conflicted is logged by the server at debug level and not returned.
- The merge is at most O(lines + edits²) with the diff's edit bound of 1,000 per side; a pair of
  versions past it conflicts.
- The tiers are unaffected: merging happens only on the server, and only `Rebase`, `Revert` and `Land`
  call it.

## Acceptance criteria

- Two changes to different parts of one file rebase, land, and revert cleanly, and the result holds
  both.
- Overlapping, touching, and same-point edits conflict, listing the path once.
- A property test merges random edits made on a common base against a model that applies hunks by
  construction, and checks the merge is symmetric in which side is ours, for results that do not
  conflict.
- Non-text, over-bound, delete-versus-modify, and kind-versus-kind cases conflict as before.
- `gw show` of a merged rebase prints `merged`.
- The deterministic simulation's invariants still hold with merging on, including that concurrent
  landers produce the same final tree in any order when their edits do not overlap.

## Open questions

- **Should a clean merge be refused when the same lines moved?** Git does not detect moves, and neither
  do we. A later option is to ask the author to review a `merged` changeset.
- **Should `Land` offer an opt-out** (a request flag) for callers that want file-level conflicts, such as
  a release branch? Not proposed; add it if a caller shows up.
- **Whitespace-only differences.** Treated as differences. Ignoring them is a policy choice for later.
