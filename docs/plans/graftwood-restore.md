# Plan: Restore

- **Status:** In progress (phase 12)
- **Specification:** [`../specs/graftwood-restore.md`](../specs/graftwood-restore.md)
- **Builds on:** [`graftwood-agent-skill.md`](graftwood-agent-skill.md), whose recoveries
  this shortens, and [`graftwood-client-daemon.md`](graftwood-client-daemon.md), whose
  `gw status` it must agree with.

## Goal

`gw restore PATH...` drops the local change to the named paths, and the skill teaches the
shorter `UpdateConflict` recovery, with a test that performs it.

## Non-goals

As in the spec: other sources, undoing a commit, a bare restore, keeping the dropped change.

## Design

A tracked file's base content is already named in `.gw/state`: each `FileState` holds the base
`blob` and `kind` (`gw status` and `gw update` compare disk against it). So restore needs no
tree walk and no new server call: it fetches those blobs by id (`fetch_objects`, verified, as
`update` does), writes them with `workcopy::write_files` with `replace: true` (which already
refuses `.gw`, symlinked parents, and escaping paths), and refreshes the state's size and
mtime for each so the next `status` is clean. A local addition is a file on disk with no state
entry, found by the same scan `status` does; it is removed with `workcopy::remove_file`.

- `crates/graftwood/src/commands/restore.rs`: the command; `Restored` result (a list of
  `Restored::File(path)` / `Restored::Removed(path)`).
- `crates/graftwood/src/cli/mod.rs`: `Command::Restore { paths, dir }` and its output.
- `crates/graftwood/src/error/mod.rs`: `Error::NothingToRestore { path }`.
- `skills/graftwood/`: `commands.md` and `recovery.md`.

## Tasks

Each starts with a failing test and ends with the four contract commands green.

### 1. The command

- Tests first, in `commands/test.rs` or the command's own `test.rs`: a changed file, a deleted
  file, an added file, a directory, an unchanged file (no output), an unnamed changed file
  left alone, a path that matches nothing (`NothingToRestore`, nothing written), `.gw/state`
  and `../x` refused, an executable's mode restored, and `status` clean afterwards.
- Implement it; check every path before any write; fetch and verify before the first write.
- A test with the server unreachable: files unchanged, error names the server.

### 2. The CLI and the error

- `gw restore PATH... [--dir DIR]` parses; none is refused by the parser; output is one
  `restored PATH` or `removed PATH` per path.
- `Error::NothingToRestore` message, and the skill's error-table test learns it.

### 3. The skill

- `commands.md` gets the command; `recovery.md` gets the in-place recipe for `UpdateConflict`
  (the fresh-clone recipe stays for `CommitConflict`, whose conflicts are on landing).
- A scenario in `skill/scenarios.rs` performs the recipe: edit, conflict, copy aside,
  `gw restore`, `gw update`, reapply, commit, and the skill test runs it.

### 4. Docs

- Spec Implemented, this plan Done, the roadmap, the architecture's phase list, both indexes.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --all-targets --all-features
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

## Completion checklist

- [ ] 1. The command
- [ ] 2. The CLI and the error
- [ ] 3. The skill and its scenario
- [ ] 4. Docs and indexes
