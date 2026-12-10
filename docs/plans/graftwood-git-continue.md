# Plan: Importing on from an export

- **Status:** Done (phase 16)
- **Specification:** the ingestion spec's
  [Continuing from an export](../specs/graftwood-git-ingestion.md#continuing-from-an-export)
- **Builds on:** [`graftwood-git-ingestion.md`](graftwood-git-ingestion.md) and
  [`graftwood-git-export.md`](graftwood-git-export.md), whose notes it reads.

## Goal

`gw git import` onto a ref whose tip is a native changeset that was exported continues from the
exported commit instead of refusing, so a team can export, push, take git commits, and import them.

## Non-goals

As in the spec: grafting a git history under a native root, and reconciling a ref and a branch that
both moved.

## Design

- `Reader::annotated(notes_ref)`: the commits that carry a note, from one `git notes list`.
- `resume`: when the tip has no `git.commit`, walk the branch's first-parent line newest first and
  take the first annotated commit whose note (`Note::parse`) names the tip; use it as the recorded
  commit. Otherwise `NotAnImportRef` as before.
- Nothing else changes: the pending list, the diff base, the parent of the first new changeset
  (the tip), and the ref swap are the existing ones.

## Tasks

Each starts with a failing test and ends with the four contract commands green.

### 1. The lookup

- Tests first: `annotated` lists the commits with notes and none without; a missing notes ref is an
  empty set.

### 2. Resume

- Tests first, in `resume/test.rs`: a tip exported at a commit with newer commits after it resumes
  after it; a tip whose note is on an older commit than the newest annotated one (the ref moved
  on) is `NotAnImportRef`; no notes ref is `NotAnImportRef`; a branch rewritten away from the
  exported commit is `NotAnImportRef`.

### 3. End to end

- Tests first, in `ingest/test.rs`: native history on a server, `gw git export` into a new
  repository, git commits added, `gw git import` into the same ref: the new changesets chain on
  the native tip with `git.commit`, every snapshot equals git's, and a second import creates nothing.
- The skill's `git.md` and the specs are updated; a scenario in the skill tests performs it.

### 4. Docs

- Specs, plan Done, roadmap, indexes.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --all-targets --all-features
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

## Completion checklist

- [x] 1. The lookup
- [x] 2. Resume
- [x] 3. End to end and the skill
- [x] 4. Docs and indexes

## What changed in the build

- **No new error and no change to the pending logic.** The lookup only supplies the commit the
  tip was exported as, in place of a `git.commit` the tip does not have; everything after it (the
  pending list, the check that the next commit's first parent is the recorded one, the diff base,
  the parent of the first new changeset) is the existing code.
- **`mod notes` became `pub(crate)`** in the export module so import can parse its notes, and
  `Reader::annotated` reads the notes reference's list once.
- **The first-parent line is searched newest first,** and only annotated commits cost a `git notes
  show`. A note naming an older changeset does not match, which is what keeps a ref that moved on
  after the export refused.
- **Tests that found nothing wrong:** the end-to-end (native history, export, git commits, import)
  and the refusals passed on the first run.

## Mutation checks

| Guard | Mutation | Caught by |
| --- | --- | --- |
| Only a commit whose note names the tip matches | any annotated commit accepted | `a_ref_that_moved_on_after_the_export_or_was_never_exported_is_still_refused` |
| Only the commits after the exported one are pending | everything pending | `a_native_history_exported_and_then_committed_to_in_git_is_imported_on_from_the_export` |

Removing the early return for an empty notes list changes nothing a test can see: the loop then
skips every commit and finds none. It saves reading the first-parent line, and is an equivalent
mutant, not a guard.
