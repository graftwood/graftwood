# Plan: Text merge

- **Status:** Done (phase 20)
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

- [x] 1. The merge, pure: `textmerge/mod.rs`, `test.rs`. Tests first: disjoint edits merge, overlapping,
  adjacent, and same-point conflict, identical edits taken once, final newline, bounds, non-text; a
  property test against a model, and symmetry.
- [x] 2. Replay: merge a both-modified path; `RebasePlan::Merge`; store blobs in `apply_plan` and
  `commit_if_tip`; `merged` metadata; revert shares it. Tests: rebase, revert, and land merge; the
  non-text, delete-versus-modify, and kind cases still conflict; a dropped merge; the cost test stays flat.
- [x] 3. Server, client, and `gw`: no new request, so integration tests that two agents editing one file
  both land, `gw show` prints `merged`; the skill's recovery text.
- [x] 4. The simulation: a sweep with overlapping and disjoint edits to one file keeps its invariants.
- [x] 5. Records: spec Implemented, plan Done with what the build found and a mutation table, the rebase
  spec, API spec, ROADMAP, indexes; coverage, clippy, docs.

## What changed in the build

- **Planning stays a read.** A merged file has to be stored, and rebase planning runs under the read
  lock, so `RebasePlan` gained `Merge { request, blobs }` and `apply_plan` and `commit_if_tip` store the
  blobs (content-addressed, so storing twice is harmless) before they append. A lost landing race
  stores nothing.
- **The kind rule collapsed.** With two kinds to choose from, both sides cannot change it to different
  values, so the spec's "a kind changed two ways conflicts" cannot happen; the code and spec say so.
  A symlink is not merged at all.
- **The adjacent rule is git's.** Hunks conflict when their base ranges intersect as closed intervals,
  so an edit on the line next to another conflicts, as in git, and a line apart merges.
- **The existing whole-snapshot model test** needed a model of the new rule. Its files are one line
  each, so the model merges a file whole: the side that changed it wins, and two different changes
  conflict.
- **Simulation:** `WriterKind::Editor` lands a one-line edit of a shared file, four lines apart from
  every other editor's, so a landing on a moved ref has to merge. The seventh invariant checks that each
  editor's last landed edit is on its line at the end. It holds through injected storage failures,
  including a failure after the write.
- **Not built:** conflict markers, renames, a `Land` opt-out, ignoring whitespace.

## Mutation checks

| Guard | Mutation | Caught by |
| --- | --- | --- |
| Touching hunks conflict | the closed interval made half open | `overlapping_adjacent_and_same_point_edits_conflict` |
| A line apart merges | one line of slack added | `a_line_apart_is_enough_to_merge` |
| The same edit on both sides is taken once | the check removed | `the_same_edit_on_both_sides_is_taken_once` |
| Non-text is refused | the UTF-8 and NUL check removed | `a_file_that_is_not_text_or_is_too_big_does_not_merge` |
| The byte and line bounds | each removed | the same test |
| A symlink is not merged | the kind check removed | `a_kind_changed_on_one_side_wins_and_a_symlink_conflicts` |
| A kind one side changed wins | the target's kind always taken | the same test |
| A merge equal to the target creates nothing | the check removed | `a_merge_that_leaves_the_target_as_it_is_creates_nothing` |
| The merged paths are recorded | the metadata dropped | `a_file_edited_in_two_places_merges_and_records_the_path` |
| The merged blob is stored | the store step removed | `disjoint_edits_to_one_file_land_together_and_survive_a_restart` |
