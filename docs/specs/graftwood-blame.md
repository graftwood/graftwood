# Graftwood blame

- **Status:** Implemented (phase 19)
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#delivery-phases)
- **Related:** [`graftwood-data-model.md`](graftwood-data-model.md), [`graftwood-api.md`](graftwood-api.md),
  [`graftwood-agent-context.md`](graftwood-agent-context.md)
- **Plan:** [`../plans/graftwood-blame.md`](../plans/graftwood-blame.md)
- **Phase:** 19 of the [delivery phases](graftwood-architecture.md#delivery-phases)

`Blame` says, for each line of a file at a changeset, **which changeset last wrote it**. It is a
server-side query over the first-parent history of one path, so a client needs neither the history nor
the old versions. The protocol gains one read (1.7) and `gw` gains `gw blame`.

## Problem

Graftwood keeps history and file-level path history (`Log` by path), which says which changesets touched
a file. It does not say which of them wrote a given line, and an agent or a reviewer asking "why is this
line here, and who or what wrote it" must fetch every version and diff them itself, which is the
cost the design exists to avoid. With [agent context](graftwood-agent-context.md) on commits, the answer
to "who" can include the agent and the session, if the line is traced to its changeset.

## Goals

- For a file at a changeset, name the changeset that introduced each line, from the server.
- Cost that follows the file's path history and its size, never the repository's.
- A bounded answer: a limit on the file and on the work, refused with a named error.

## Non-goals

- **Renames and copies.** A rename is a delete and an add in a changeset, so blame follows a file
  only through the changesets that changed *that path*, and a renamed file's lines belong to the
  changeset that created the new path. Copy and move detection is left for later, as the data
  model says.
- **Merges.** Blame follows the first-parent line, as `Log` and `Diff` do. A line that arrived through a
  merge's second parent is attributed to the merge changeset, whose changes against its first parent
  include it.
- **Whitespace options, ranges, and reverse blame.** The whole file, exact lines.
- **Binary files.** Blame is for text.

## Proposed behavior

`Blame { changeset, path }` returns the changeset that last wrote each line of the file at `path` in
`changeset`'s snapshot.

`GET /v1/changesets/{id}/blame/{*path}` (protocol 1.7) answers:

```json
{ "lines": 3, "runs": [ { "start": 1, "lines": 2, "changeset": "<id>" },
                        { "start": 3, "lines": 1, "changeset": "<id>" } ] }
```

- Lines are numbered from 1. A **run** is consecutive lines with the same changeset; runs are in line
  order and cover every line exactly once. A file of no lines has no runs. A line is the bytes up to
  and including `\n` (a final line with no newline is a line).
- A line belongs to the **newest changeset on the first-parent line, at or before `changeset`, whose change
  to the path made that line what it is**: the line is in that changeset's version, and is not in the
  version before it by a line-by-line comparison (longest common subsequence of whole lines). A line
  that is unchanged across a changeset keeps the older owner.
- The file is created by some changeset on the line: its lines belong to it or to later ones, never to a
  changeset before the path existed. If the path was deleted and added again, the add owns every line
  that was not in a version after it.
- The file must be text: a file with a NUL byte is `Malformed`. A symlink or a directory at the path is
  `NoSuchPath`, as for `ReadFile`.
- **Bounds.** At most 100,000 lines and 16 MiB in the file (`LimitExceeded` past either), and at most 5,000
  versions of the path walked (`LimitExceeded`). Inside one comparison, a pair of versions that differ by
  more than 1,000 inserted-or-deleted lines is treated as wholly rewritten: its lines go to the newer
  changeset, which is correct and less precise.

`gw blame PATH [--ref REF]` prints one line per file line, in the form
`<short id> <author> <n>) <text>`, and `gw --json blame PATH` prints the runs with each changeset's
`author` and `metadata` (so a reader sees `agent.model` without a second call).

## Invariants

- Blame reads and changes nothing, and the same changeset and path always give the same answer.
- Every line is attributed to exactly one changeset, which is on the first-parent line of `changeset`
  and changed the path.
- A run's lines are exactly the lines of the file at `changeset`: concatenating them gives the file.

## Acceptance criteria

- For a history of edits (lines added, edited, deleted, a file created, deleted, and created again), the
  answer for every line equals the one computed by brute force from every version.
- A line unchanged across many changesets is attributed to the oldest of its owners.
- A text file with a NUL, a missing path, a directory, and a file past each bound are the errors above.
- A file edited by an agent commit shows that commit's `agent.*` metadata in `gw --json blame`.
- The cost of blaming a file is its versions and size: a repository of ten thousand other files changes
  nothing about it.

## Open questions

- **Rename following.** Following a path across a delete-and-add of the same content is the first
  extension: it needs a similarity rule, and a decision on whether it is server-side.
- **Caching.** Blame of a changeset is immutable and could be cached per `(changeset, path)` like any
  derived data; whether it is worth the store is a measurement for later.
