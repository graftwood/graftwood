# Concepts

## Changesets and the base

A **changeset** records which files changed relative to its first parent (added, modified with their new content, deleted), an author, a message and a time. It does not store a snapshot. The server builds it, so it is valid by construction.

Your working copy's **base** (`@`) is the changeset it was checked out at or last updated to. `gw status` and `gw diff` show your files against the base.

## No push

Committing creates a changeset **on the server** and moves your base to it. Other people cannot see it on `main` until it is **landed**. A committed-but-unlanded changeset still exists: you can land it later with `gw land <id>`, rebase it, or revert it. Keep the IDs `gw commit` prints.

## Landing

`gw land` (or `gw commit --land`) asks the server to make `main` include a changeset. If `main` moved since your base, the server rebases your changeset onto it. Outcomes:

- `landed`: done. `rebased` says how many changesets were replayed.
- `already_landed`: `main` already contains it. Nothing to do.
- `conflicts`: your change overlaps work that landed after your base. `main` is unchanged. Exit 3.
- `contended`: `main` kept moving while the server tried. Safe to try again. Exit 4.

There is no merge queue and no lock. Many people land at once.

## Refs

Refs are rare on purpose: `main`, and `release/...`. They are single compare-and-swap pointers. `gw refs` lists them. Do not look for feature branches: a feature is a changeset (or a stack of them) that you land.

## History is first-parent

`gw log` and `gw blame` follow the **first-parent line**: for a merge, what it brought in is credited to the merge. `gw log PATH` lists changesets on that line that touched the path (a file, or anything under a directory).

## Conflicts are data

When two changes overlap, the server (for landing) or the client (for `gw update`) reports exactly which paths and why, and keeps all versions. Resolving is a decision about content, not a failure to recover from.

## Derived data

History, blame, ancestry and path search are answered by the server from precomputed indexes, so they stay fast without a local copy of history. You never run anything to build them.
