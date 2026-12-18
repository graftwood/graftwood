# 0073: Export writes git history with fast-import and does not reproduce SHAs

Status: Accepted. Roadmap: 10.14 and 10.16.

## Decision

- **Export uses one `git fast-import` process.** Each changeset becomes a `commit` command with its mark, author, message and timestamp; each changed file is an `M` with inline content and each removal a `D`. Branches end with a `reset`. A long-lived process writes packs and trees in one pass, handles merge parents with `merge`, and can continue an existing history with `from`.
- **Merge parents are `merge` lines and empty commits are kept.** The first parent is `from`, every other parent a `merge`, and the file commands are the changeset's first-parent diff (fast-import does not merge trees itself, so the diff must supply the merged content). A changeset with no changes is still a commit, so ancestry and generation numbers survive.
- **The tree is materialized from the changeset delta.** For a root changeset the changes are written directly; for every other changeset the server's diff against its first parent gives the added, modified and removed paths. The stream supplies content for the added and modified files and `D` for the removed ones, so no full tree is read per commit.
- **Stream fields are made safe for fast-import.** A path with quotes, backslashes, control characters or non-ASCII bytes is C-quoted the way fast-import expects; a branch name must follow git's ref rules or the export refuses; and the author is one line with control characters replaced and is never empty (`unknown <unknown>` when a changeset has no identity). Changeset fields are untrusted input to a git process.
- **Author and committer are the changeset's author and time.** A changeset has one identity and one time (ADR 0067), so export writes `committer` equal to `author` and the same timestamp, with timezone `+0000`. Export is therefore deterministic: the same changesets exported onto the same base produce the same object IDs.
- **No git-only data is stored to force an exact round trip.** Committer identity, the author's timezone, encoding headers and signatures are not kept. An imported commit exported again has the same tree, parents, message, author and time as the changeset holds, but a new object ID; only a git commit whose original data was fully representable could have the original ID, and these fields make that impossible in general.
- **The mapping records exported commits.** Imported and exported object IDs both map to the changeset (ADR 0068), which is how an incremental export finds its base and how a later verification finds the changeset for a git commit. The reverse lookup may return either object ID for a changeset that was imported and exported; export only relies on the forward direction.

## Why

`fast-import` is git's own fast path for building objects and packs, and it already understands merges, modes, symlinks, inline content and resets. Writing loose objects by hand would reimplement tree encoding and packing for no benefit. Storing committer, timezone and signature in the changeset would add fields the model does not use, every derived type would carry them, and nothing else in graftwood needs them; the tree and the message are what a migration must preserve.

## Consequences

- Export is deterministic but not SHA-preserving. The migration guide (10.23) and `verify-import` compare trees, parents and content, not object IDs.
- A native changeset exported once and then again onto the same base produces the same git commit, because committer, time and message are fixed.
- The first export of a ref with history already in the target repository needs the target tip to map to a changeset (10.18); otherwise it is refused rather than guessing.
- Signatures are not exported and cannot be verified after a round trip; this is part of the loss table.

## Open

- Retaining original committer, timezone and signature to reproduce imported object IDs exactly. It would need a separate git-only record, and no task needs it.
