# Plan: Importing on from an export

- **Status:** In progress (phase 16)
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

- [ ] 1. The lookup
- [ ] 2. Resume
- [ ] 3. End to end and the skill
- [ ] 4. Docs and indexes
