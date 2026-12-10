# Graftwood restore

- **Status:** Implemented (phase 12)
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#delivery-phases)
- **Related:** [`graftwood-client-daemon.md`](graftwood-client-daemon.md),
  [`graftwood-agent-skill.md`](graftwood-agent-skill.md)
- **Plan:** [`../plans/graftwood-restore.md`](../plans/graftwood-restore.md)
- **Phase:** 12 of the [delivery phases](graftwood-architecture.md#delivery-phases)

`gw restore PATH...` puts the named paths of a working copy back to what the
changeset it was made from holds, dropping the local change to each. It changes
no protocol and no server; it is a client command.

## Problem

The agent skill's two commonest recoveries, `UpdateConflict` and
`CommitConflict`, both end in a fresh clone with the edit reapplied by hand,
because conflicts are per path and `gw` cannot drop one path's local change.
Deleting the file does not do it: a deletion is itself a local change to that
path, so `gw update` refuses again, or the deletion is committed. A fresh clone
costs a whole checkout to undo one file, and it abandons every other edit in the
working copy.

## Goals

- Drop the local change to a named path, and only that path.
- Make the `UpdateConflict` recovery four short steps in place: set your edit
  aside, `gw restore` the conflicting paths, `gw update`, apply the edit again.
- Never touch a path that was not named, the working copy's state directory, or
  anything outside the working copy.

## Non-goals

- **Restoring from another changeset or ref.** The base is the only source. A
  checkout of other content is `gw clone`.
- **Undoing a commit.** That is `gw revert`, which acts on the ref.
- **Restoring the whole working copy with no path.** A bare `gw restore` is
  refused; naming the paths is the safety.
- **Keeping the dropped change.** `gw` does not save it. The skill says to copy
  the file aside first.

## Proposed behavior

```text
gw restore PATH... [--dir DIR]
```

Each `PATH` is a path in the repository (`/`-separated, relative to the working
copy's root), naming a file or a directory.

| What the path is locally | What `restore` does | Line printed |
| --- | --- | --- |
| a tracked file that was changed | writes the base content back, with its mode | `restored PATH` |
| a tracked file that was deleted | writes it back | `restored PATH` |
| a file that is not tracked (added locally) | removes it | `removed PATH` |
| a tracked file that is unchanged | nothing | none |
| a directory | each of the above for everything under it, in path order | one line each |

- A path that is neither tracked nor a local file, and has nothing under it, is
  `NothingToRestore { path }`, and nothing is written for any path of the call.
  The command checks every path before it changes any.
- A path in the working copy's state directory (`.gw`), or one that leaves the
  working copy, is refused as every checkout is (`UnsafePath`).
- The base content comes from the server (or the daemon's store) by blob id,
  verified against its hash like any fetched object; the working copy's state
  already records each tracked file's base blob. A server that cannot be reached
  fails the command with the files unchanged.
- After `restore`, `gw status` no longer lists the path.
- With no `PATH`, the command is refused by the argument parser.

## Invariants and constraints

- **Only named paths change.** Every other file, and `.gw/state` for every other
  path, is byte for byte what it was.
- **All or nothing.** The paths are checked, and every blob fetched and verified,
  before the first file is written.
- **The result is the base.** A restored file's content hashes to the blob the state
  records for it, and its executable or symlink kind is the base's.

## Acceptance criteria

- A changed, a deleted, and a locally added file are each restored or removed,
  and `gw status` is clean for them afterwards.
- A directory restores everything under it and nothing outside it.
- An unnamed changed file keeps its change.
- A path that matches nothing is `NothingToRestore` and no file is written.
- `.gw` and escaping paths are refused.
- With the server down, the files are unchanged and the error names the server.
- The `UpdateConflict` recipe in the skill works end to end, and a test performs it.

## Open questions

- **`--keep`.** A way to move the dropped change aside instead of losing it (as
  `path.orig`) would remove the skill's copy-it-first step. It adds files the
  working copy would then show as new, so it is left out until it is asked for.
