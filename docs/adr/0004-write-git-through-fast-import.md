# 4. Write git through `git fast-import`

- **Status:** Accepted
- **Date:** 2026-12-05

## Context

Git export ([`graftwood-git-export.md`](../specs/graftwood-git-export.md))
writes one commit per changeset into a repository. The commit's id must be a
pure function of its content, so every byte of the author and committer idents,
the `encoding` header, and the message has to be written as given, and a commit
must cost its changes rather than the size of its tree. The options mirror
[ADR 0003](0003-read-git-through-the-git-binary.md): `gix`, `git2`, or the
`git` binary.

Within the binary, one process per object (`hash-object`, `mktree`,
`commit-tree`) is too slow at 10,000 commits, and `fast-import` is the one git
command built to write many objects through one pipe.

## Decision

Run one `git fast-import --quiet --done` child per window of changesets.
Blobs and commits are sent as a stream; the child keeps the tree of the branch
it is building in memory and applies each commit's `D`, `M`, and `deleteall`
lines to it. Commits name each other by mark inside a window and by id across
windows. `get-mark` returns a commit's id on stdout while the child is still
running.

The child writes only to *scratch* references, `refs/graftwood/<name>`, which
the writer deletes when it finishes or is dropped. It cannot compare-and-swap
against a value read earlier, so the real branch and notes reference are moved
afterwards by `git update-ref <ref> <new> <old>`.

A spike confirmed what the design needs: `get-mark` answers immediately on an
open pipe; idents and messages are written byte for byte, with nothing added;
`from` accepts an existing commit id, `merge` adds parents, and `encoding` sets
the header; a path may change from a file to a directory with a `D` first; `N`
writes notes; SHA-256 repositories work; and paths are safe when quoted C-style.
A `from` that names an all-zero id is read as "nothing", not as an error.

## Consequences

- No new Rust dependency, and no tree-building code of ours.
- The commit's tree is built by git, so a mistake in the diff of a changeset is
  not hidden by a second implementation. `--verify` still rebuilds from the
  snapshot (`deleteall`) and compares.
- `git` must be on the `PATH`; its absence is a `GitFailed` error.
- A killed run leaves unreferenced objects and possibly one scratch reference;
  neither affects the branch.
- The writer is the only code that writes to a repository, and it never touches
  the working tree, the index, or `HEAD`.
