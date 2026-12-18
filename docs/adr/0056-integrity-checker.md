# 0056: Integrity checker

Status: Proposed. Roadmap: 8.5. Chosen by Claude while building Phase 8, awaiting confirmation.

## Context

Storage layers already verify what they read: a blob, tree or changeset that does not hash to its ID is refused when it is fetched. But nobody reads most of a repository most of the time, so damage (a lost object, a bad restore, a failed disk, a cache that disagrees with the changes) can sit unnoticed until someone asks for exactly that object. Backups and garbage collection (8.4, 8.6) both need a way to say "this repository is whole".

## Decision

`graftwood-server fsck REPO` checks one repository, reads only, and reports every problem it finds instead of stopping at the first (the output is bounded, the count is not). It checks:

- every changeset in the log decodes and hashes to its ID, its parents are in the log, and the ancestry index (parents and generation numbers) agrees with it;
- every ref, and every value any ref has had, names a changeset that exists;
- the root tree of every changeset can be built, every tree reachable from those exists and hashes to its ID, and every blob they name exists.

Two options go further, because they cost more: `--blobs` reads every blob and checks its content against its ID, and `--recompute` rebuilds every root tree from the changes alone and compares it with the cached one, so a wrong cache cannot hide. Rebuilding writes the trees it computes, which are content-addressed and so identical to what is stored when all is well. The exit code is 0 if clean, 1 if any problem was found, 2 for usage errors, so it can gate a backup, a restore (8.6) or a deployment.

The checker does not repair anything. Derived data has its own `derive verify` and `derive recompute`, and damaged objects are restored from a backup.

## Consequences

- The default check costs one pass over every changeset and every distinct tree, and one existence check per blob, and is safe to run on a live server. `--blobs` costs reading the whole blob store.
- A blob store that cannot list its blobs (S3) is still fully checked, because the check follows references from the log instead of listing storage. What it cannot find is garbage nothing refers to, which is what `gc` is for.
