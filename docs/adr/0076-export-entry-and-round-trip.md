# 0076: Export is a client command, and a round trip does not keep git IDs

Status: Accepted. Roadmap: 10.20 and 10.24.

## Decision

- **Export runs in the client**, as `gw export PATH [--ref NAME] [--init]`. The server supplies history, diffs, blob content and the git mapping, and answers `CanReadAll`; it never runs git and never writes a repository. A server-side export job runs the same command with a token and a mounted directory.
- **There is no separate server-side export API.** The operations export needs already exist: `History`, `DiffChangesets`, `GetRootTree`, `GetTree`, `GetBlob`, `GitForChangesets` and `CanReadAll`. Adding a server-side writer would put git and a writable filesystem on the server for no capability the client lacks.
- **A graftwood-native history is not expected to round-trip to the same git SHAs.** Export produces a deterministic commit for every changeset, but its object ID is a new one unless every original git field was representable. The tree, parents, author, message and time are preserved; the committer, the author's timezone and any signature are not, because a changeset has none of them (ADR 0067, 0073).
- **The loss table is part of the product.** `docs/migration.md` states exactly what import and export keep and lose, and `gw verify-import` checks the kept parts against the source. A round-trip test compares trees, modes, parents and metadata, never object IDs.

## Why

The client is where the git repository and the git binary are. The reads export needs are already permitted and tested, and `CanReadAll` makes the one condition it needs explicit. Trying to reconstruct committer identity, timezone and signatures on export would invent data and still not reproduce the original object ID, while making the result look more faithful than it is. Stating the loss plainly is more useful for a migration than a fragile identity guarantee.

## Consequences

- Migrations from git and back keep content and history shape, not git object IDs or tags.
- Tests for export and round-trip assert trees, modes, parent order, author, message, timestamp and commit count.
- A future exact-identity mode would need a git-only side record and a separate ADR; nothing in Phase 10 depends on it.

## Open

- Preserving tags (a tag model or a side table), and exact commit identity, are both future work.
