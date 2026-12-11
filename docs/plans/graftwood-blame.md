# Plan: Blame

- **Status:** In progress (phase 19)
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

- [ ] 1. The diff
- [ ] 2. The engine
- [ ] 3. Protocol, route, client, daemon
- [ ] 4. `gw blame` and the skill
- [ ] 5. Records
