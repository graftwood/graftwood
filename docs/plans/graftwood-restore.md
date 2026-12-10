# Plan: Restore

- **Status:** Done (phase 12)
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

- [x] 1. The command
- [x] 2. The CLI and the error
- [x] 3. The skill and its scenario
- [x] 4. Docs and indexes

## What changed in the build

The design held. Notes on what the build found:

- **Base content needed no lookup,** as designed: the state's `FileState.blob` is the base blob
  for every tracked file, so the command fetches blobs by id, and a file added locally is found
  by the same observation `status` uses (`Found.added`). The observation runs on a copy of the
  state, since it brings a state in line with the disk.
- **A path is checked before anything is written, and so are the blobs:** a path that names
  nothing, or the state directory, fails the whole call; with the server down the files and
  `.gw/state` are byte for byte what they were.
- **`NothingToRestore`** is a new client error, taught in the skill's table.
- **The skill** has `gw restore` in `commands.md` and a restore recipe for `UpdateConflict` in
  `recovery.md`; a scenario test performs it (conflict, set the edit aside, restore, update,
  reapply, commit). `CommitConflict` still uses the fresh-clone recipe, since its ref has moved on.

## Mutation checks

| Guard | Mutation | Caught by |
| --- | --- | --- |
| Only named paths change | the match by whole components replaced by a string prefix | `a_directory_restores_everything_under_it_and_nothing_outside` (it has a sibling, `src.txt`) |
| A path naming nothing is refused before any write | the check disabled | `an_unchanged_file_prints_nothing_and_a_path_that_matches_nothing_writes_nothing` |
| The state directory is refused | the check disabled | `the_state_directory_and_paths_that_leave_the_working_copy_are_refused` |

The first run of the first mutation was invalid: the test it names had no sibling path, so a
prefix match was not distinguishable from a component match; the test gained `src.txt`.
