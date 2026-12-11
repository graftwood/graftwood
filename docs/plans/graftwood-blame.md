# Plan: Blame

- **Status:** Done (phase 19)
- **Specification:** [`../specs/graftwood-blame.md`](../specs/graftwood-blame.md)
- **Builds on:** [`graftwood-derived-data.md`](graftwood-derived-data.md), whose path history it walks,
  and [`graftwood-agent-skill.md`](graftwood-agent-skill.md), which teaches it.

## Goal

`Blame` in the engine, over HTTP, in the client, as `gw blame`, with `--json`, and in the skill.

## Non-goals

As in the spec: renames, merges' second parents, ranges, binary files.

## Design

- `graftwood-proto/src/blame/`: `BlameRun { start, lines, changeset }`, `BlameResponse { lines, runs }`;
  protocol 1.7.
- `graftwood-core/src/blame/`: `diff.rs` (a Myers diff on whole lines, with a bound on the edit
  distance, returning matched line pairs), and `mod.rs` (`Repository::blame`): read the file at
  `changeset`, walk `log_path` newest first for the changesets that changed the path, and for each pair
  of consecutive versions carry the still-unowned lines back through the matches and give the rest to the
  newer changeset.
- `graftwood-server`: `GET /v1/changesets/{id}/blame/{*path}`.
- `graftwood` client: `blame(changeset, path)`; `gw blame PATH [--ref REF]`, text and `--json`.
- The skill, `commands.md`.

## Tasks

Each starts with a failing test and ends with the four contract commands green.

### 1. The diff

- Tests first: identical, empty, insertion, deletion, replacement, repeated lines, and the edit bound; a
  property check against a simple dynamic-programming LCS on random small inputs (matched pairs are an
  increasing common subsequence of the maximum length when under the bound).

### 2. The engine

- Tests first: a brute-force oracle (blame every line by walking every version) agrees on seeded random
  histories of edits; created, deleted, and re-created files; unchanged lines keep the oldest owner; the
  bounds and errors.

### 3. Protocol, route, client, daemon

- Tests first: the wire form; the route over HTTP including the errors; the client; the daemon forwards it.

### 4. `gw blame` and the skill

- Tests first: the text lines, `--json` with metadata, a ref name, a missing path; the skill's tests parse
  the new commands.

### 5. Records

- Spec Implemented, plan Done with mutation checks, roadmap, architecture, indexes.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --all-targets --all-features
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

## Completion checklist

- [x] 1. The diff
- [x] 2. The engine
- [x] 3. Protocol, route, client, daemon
- [x] 4. `gw blame` and the skill
- [x] 5. Records

## What changed in the build

- **The engine uses the repository's own public reads** (`stat`, `read_file`, `log_path`) rather than a
  new internal trait, so blame is a module of `graftwood-core` and no query internals changed.
- **Myers' algorithm is written here,** about eighty lines with a bound, instead of adding a diff
  crate: a dependency is a design decision, and blame needs only the matched pairs. A property test
  compares it with the textbook table on four hundred random inputs. The edit bound is 1,000 (the spec
  first said 4,000): the walk back keeps the diagonals of every step, which is quadratic in the edit
  count, and 1,000 keeps that at a few megabytes.
- **Owners by construction.** The engine test's oracle builds histories of unique lines, so each
  line's writer is known without a second implementation of blame, and sixty seeds agree.
- **Clippy found the casts and one-letter names** in the first diff; the arithmetic is now in two
  small conversion helpers and named coordinates.
- **Not built:** following a path across a rename, and caching a blame, as the spec says.

## Mutation checks

| Guard | Mutation | Caught by |
| --- | --- | --- |
| A line unchanged across a changeset keeps its older owner | every live line given to the newer changeset | `a_line_unchanged_across_many_changesets_keeps_its_oldest_owner` |
| A path that did not exist is wholly its creator's | the missing older version replaced by the newer | `a_file_deleted_and_added_again_is_owned_by_the_add_and_a_final_line_needs_no_newline` |
| Neighbours with one owner are one run | runs never merged | `each_line_belongs_to_the_changeset_that_wrote_it_and_runs_merge` |
| A file with a NUL is not text | the check dropped | `an_empty_file_has_no_runs_and_the_errors_are_the_ones_the_spec_names` |
| A file past the line bound is refused | the check dropped | `a_file_with_too_many_lines_and_a_path_with_too_many_versions_are_refused` |
| The diff stops at the shortest edit | the stopping point shifted | the diff's tests |
