# 9. Removing a committed secret

- **Status:** Proposed
- **Date:** 2026-12-11

## Context

Changesets are immutable and content addressed. A file committed once exists in every changeset after it that does
not delete it, and a deleted file still exists in the history. Graftwood has no operation that removes content from
a repository's history, and unreferenced objects are never collected. People commit keys, tokens, and personal data
by mistake, and a hosting customer will expect to be able to deal with it.

The mitigation that always applies is to **revoke and rotate the secret**; removal from history only limits further
exposure. Beyond that there are three real mechanisms:

- **Rewrite into a new lineage.** `gw git export`, a rewrite with git's own tools (`git filter-repo`), and `gw git
  import` into a new repository produce a history without the content. Ids change and clones must be redone. It
  works today, offline.
- **Redaction in place.** Replace an object with a tombstone that keeps its id but not its bytes. Breaks the
  rule that every object hashes to its id, so every read, cache, and verifier needs a redacted case, and clones that
  already hold the bytes keep them.
- **Rewrite in place on the server.** Produces new ids for every descendant and moves refs; needs the same
  ripple through clones as the first and a server operation guarded by an `admin` scope.

## Decision (proposed)

State the stance now, ship the documented path, and defer an in-place operation until garbage collection exists.

- **Stance, written into the hosted documentation:** a committed secret must be treated as exposed; rotate it first.
  Removing it from history is possible by rewrite into a new repository and does not undo exposure to anyone who
  already cloned.
- **Document the rewrite path** end to end (export, filter, import, repoint the platform's repository to the new
  one, tell collaborators to clone again) and test it as a procedure.
- **Deleting a repository deletes its data:** the platform removes the data directory, snapshots age out on a stated
  schedule, and the documentation says how long.
- **Garbage collection (`P7`) comes first** if an in-place operation is ever built: rewriting history without a way
  to reclaim the old objects removes nothing from disk.
- **Do not build redaction in place.** It weakens the integrity guarantee that makes caching and verification safe.
- **Reduce the chance:** the platform can scan blobs it receives (it sees them through the event stream and the
  upload route) and warn or block on known secret formats. A product feature, not a Graftwood one.

## Consequences

- No Graftwood code is needed now; the work is documentation, a tested procedure, and a retention schedule.
- Customers hear plainly what Graftwood can and cannot do, before they hit it.
- If customers need in-place removal, a later ADR designs it on top of garbage collection and the event
  stream, as a history rewrite to a new lineage the server performs, not as a mutation of existing objects.
