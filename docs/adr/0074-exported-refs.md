# 0074: Export refs as branches, never as tags

Status: Accepted. Roadmap: 10.17.

## Decision

- Every graftwood ref becomes a git branch of the same name: `main` to `refs/heads/main`, `release/X` to `refs/heads/release/X`. Nothing else is created.
- **No tags are written.** A graftwood release is a ref (`release/*`), not a tag; tags were not imported as refs (ADR 0071), so inventing them on export would create objects the round trip did not have. An annotated or lightweight tag in the source repository is not reproduced.
- A branch is written with `reset refs/heads/<name>` to the mark of the ref's tip, after all its commits. An export that changes nothing writes no ref.
- The export walks every ref named by `list_refs` (which the server restricts to `main` and `release/*`), or one with `--ref NAME`. Refs sharing history share commits; the same commit is written once and the marks point at it.

## Why

Branches are the git shape of a graftwood ref, and using the same name makes a migration and a round trip predictable. Tags are a different concept (an immutable marker that can point at any object, with its own message and signature), and graftwood deliberately has no tag type; mapping `release/*` to tags would change the ref into an object that cannot be moved and would not map back to the same ref. A future tag feature can add its own export rule.

## Consequences

- A repository migrated from git loses its tags on the way back out. The migration guide (10.23) lists this; preserving tags would need a tag model or a recorded git-tag side table.
- `gw export --ref release/1` writes `refs/heads/release/1`, which git accepts (a branch name may contain a slash).
- A force-updated graftwood ref is exported as a force-updated branch; there is no tag immutability to preserve.

## Open

- Exporting tags if graftwood ever models them.
