# 0068: A git commit to changeset mapping in the metadata store

Status: Accepted. Roadmap: 10.2.

## Decision

- **The mapping is metadata, not derived data.** `GitCommitMap` is a store trait beside `ChangesetLog` and `RefStore`, and it is part of `MetaStore`, because no changeset computation can derive which git commit produced it. It is not a `DerivedStore` value: that table is keyed by changeset ID, so it cannot answer "which changeset is this git commit".
- **A git object ID is 20 or 32 bytes.** `GitOid` is an enum of SHA-1 and SHA-256, not a padded 32-byte array, so a stored mapping keeps which algorithm the repository uses. `to_hex` is lowercase (40 or 64 characters); parsing accepts either case.
- **The mapping is per repository** (ADR 0004), like every other key, and covers both directions: `changeset_for_git_commit` and `git_commit_for_changeset`. Because one changeset can be imported from one git repository and exported to another, `git_commits_for_changeset` returns all its git object IDs and the caller picks the one that exists in the repository it means; `git_mappings` lists the repository's mappings for the integrity checker.
- **Recording is idempotent and never overwrites.** Recording the same pair again is a no-op. Recording a second changeset for a git commit that already has one fails with `GitMappingConflict`, because an incremental import that silently remapped a commit would join two histories. The SQLite write is one `INSERT … ON CONFLICT DO NOTHING` followed by a compare, so two importers racing on the same commit cannot both believe they won.
- **Several git commits may share one changeset.** Two commits with the same trees, parents, author, message and timestamp produce the same changeset ID (ADR 0067). The reverse lookup therefore returns one of them, chosen deterministically by object ID, rather than pretending the relation is one-to-one.
- **Durability is SQLite schema 8.** A new `git_commits(repo, oid, changeset)` table keyed by `(repo, oid)`, with an index on `(repo, changeset)`, is appended as migration 8. The in-memory store keeps both directions in `BTreeMap`s and passes the same conformance suite as SQLite.

## Why

Import and export both need this relation. Import uses it to skip commits it has already written, which is what makes a re-run incremental and a force-push detectable. Export uses it to know which changeset corresponds to a git commit and to continue from the last one exported. The relation cannot be recomputed from content, because the two hashes are over different bytes and the changeset has lost the committer and timezone (ADR 0067).

## Consequences

- Every `MetaStore` implementation must provide the trait; the store conformance suite checks it, and the server's faulty-store test wrapper forwards it.
- The mapping is written by whatever runs the import, which tasks 10.13 and 10.20 decide. Until then the trait has no wire operation: it exists for the import and export code and for tests.
- Garbage collection removes a collected changeset's mappings (`forget_changeset`), and `fsck` reports a mapping that names a missing changeset, so a later re-import cannot resolve to a deleted changeset.
- A repository that switches git hash algorithm mid-history is unsupported; the mapping itself would hold both, but git does not support it either.

## Open

- Whether the mapping is also exposed over the wire for a client-side import: task 10.13.
