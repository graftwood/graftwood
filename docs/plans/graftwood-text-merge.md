# Plan: Text merge

- **Status:** In progress (phase 20)
- **Specification:** [`../specs/graftwood-text-merge.md`](../specs/graftwood-text-merge.md)
- **Builds on:** [`graftwood-rebase-landing.md`](graftwood-rebase-landing.md), whose replay it extends,
  and [`graftwood-blame.md`](graftwood-blame.md), whose line diff it reuses.

## Goal

A path both sides changed merges by line in `Rebase`, `Revert`, and `Land` when the edits do not touch;
otherwise it conflicts as before.

## Non-goals

As in the spec: conflict markers, renames, binary files, semantic merging, a new request.

## Design

- `graftwood-core/src/textmerge/`: `merge(base, ours, theirs) -> Option<Vec<u8>>`, pure. It checks the
  bounds (UTF-8, no NUL, 4 MiB, 50,000 lines), diffs each side against the base with
  `blame::diff::matching`, turns the gaps between matched lines into hunks, and walks them in base order:
  a hunk from one side is taken; two hunks whose base ranges intersect as closed intervals (so
  overlapping, adjacent, and same-point) conflict unless identical; `None` is a conflict.
- `rebase/plan.rs`: `replay` tries `textmerge` on a path that would conflict when base, ours and theirs
  are all files, and on success keeps an `Upsert` of the merged blob. It returns the kept changes and
  the merged blobs and paths. The kind rule is applied here.
- Planning runs under the read lock and cannot store a blob, so the plan carries them: a new
  `RebasePlan::Merge { request, blobs }`. `commit_if_tip` and `apply_plan` store the blobs, which are
  content-addressed and so idempotent, before appending. `plan_rebase` and `plan_revert` set the
  `merged` metadata.
- Docs: the rebase spec's non-goal and open question, the API spec, the skill's recovery notes.

## Tasks

- [ ] 1. The merge, pure: `textmerge/mod.rs`, `test.rs`. Tests first: disjoint edits merge, overlapping,
  adjacent, and same-point conflict, identical edits taken once, final newline, bounds, non-text; a
  property test against a model, and symmetry.
- [ ] 2. Replay: merge a both-modified path; `RebasePlan::Merge`; store blobs in `apply_plan` and
  `commit_if_tip`; `merged` metadata; revert shares it. Tests: rebase, revert, and land merge; the
  non-text, delete-versus-modify, and kind cases still conflict; a dropped merge; the cost test stays flat.
- [ ] 3. Server, client, and `gw`: no new request, so integration tests that two agents editing one file
  both land, `gw show` prints `merged`; the skill's recovery text.
- [ ] 4. The simulation: a sweep with overlapping and disjoint edits to one file keeps its invariants.
- [ ] 5. Records: spec Implemented, plan Done with what the build found and a mutation table, the rebase
  spec, API spec, ROADMAP, indexes; coverage, clippy, docs.

## Mutation checks

Recorded when the tasks are done.
