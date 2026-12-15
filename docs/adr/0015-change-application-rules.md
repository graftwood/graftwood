# 0015: How changes are applied to trees

Status: Proposed. Roadmap: 3.4. Chosen by Claude while building Phase 3, awaiting confirmation.

## Decision
A changeset stores only the paths it touches, as a list of upserts and deletes with unique paths. The tree at a changeset is its first parent's tree with those changes applied. For each name at each directory level, a change at exactly that name is its *leaf* and changes beneath it are *nested*:

- **An upsert leaf** sets the entry to that file (regular, executable or symlink), replacing whatever was there: a file, a symlink or an entire directory.
- **A delete leaf** removes the entry. A directory goes with everything in it. Deleting a path that does not exist is an error.
- **Nested changes** need a directory. If the entry is a file the change is an error, unless a delete leaf on the same name removed it first. That is how a file becomes a directory: `delete a` plus `upsert a/b`.
- **An upsert leaf with nested changes under it** is contradictory and an error.
- **Directories that end up empty disappear.** Trees never record empty directories, as in git.
- **Order within a changeset does not matter.** Changes are grouped by path, so any ordering of the same changes gives the same tree.
- **Only the first parent decides the tree.** A merge changeset's changes are relative to its first parent, so files that exist only on a second parent appear only if the merge changeset adds them.

Applying changes is strict: anything that does not apply cleanly (a delete of a missing path, a file where a directory is needed) is an error that names the path, never a silent no-op. A server validates changes by applying them before it stores a changeset, so stored history always applies.

## Why
Strictness catches a client that is working from a stale or wrong picture of the tree, which is the usual cause of a bad changeset, instead of recording a changeset that quietly means something different. Letting an upsert replace a directory, and a delete remove one, keeps the change list short (one entry, not one per file) and makes "replace this directory with a file" expressible.

## Consequences
- The trees at every changeset are derived data. They are cached, one root per changeset, as computed, and any tree can be rebuilt from the log.
- A tool that turns the difference between two trees into a change list must follow these rules (a directory replaced by a file is a single upsert, with no deletes beneath it). The diff code does.
- Content-addressing means the same files always give the same root tree ID, however they were reached.

## Open
Renames are not a concept here: a rename is a delete plus an upsert, and rename detection is derived data (task 4.7).
