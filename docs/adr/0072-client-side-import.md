# 0072: Import runs in the client and stores its mapping on the server

Status: Accepted. Roadmap: 10.13 (and it finishes 10.10).

## Decision

- **Translation runs in the client.** `gw import` reads the git repository with the local `git` binary (ADR 0070), uploads blobs, creates changesets and then moves the mapped refs. The server never runs git and never needs a path to the repository.
- **The server keeps the mapping.** Two new operations report and record it (ADR 0068): `ChangesetsForGit` and `GitForChangesets` for reads, and `RecordGitCommits` for writes. They are protocol version 4 (operations 30 to 32), so an older server refuses them cleanly and an older client is unaffected.
- **Permissions:** both reads require read access somewhere in the repository; recording requires read and write to all of it, because it attaches data to existing changesets. Moving the refs uses the existing ref rule and therefore needs `admin`; an import that may not move refs still imports the history and lists the refs it could not move in the report's `unmoved` list. Recording mappings itself needs read and write on all paths, which an import says when the server refuses the first batch.
- **Order and resumability:** commits arrive parents-first (10.5), each is created through the ordinary `CreateChangeset` path (ADR 0016's idempotence means a re-run returns the same changeset), and mappings are recorded in batches of 100 and again at the end. An interrupted import therefore loses at most the mappings of the last batch, and re-running reads those commits again and recreates the same changesets. Refs move last, so a ref never names a changeset that is not there.
- **Incremental:** for each graftwood ref, the previous git tip comes from the ref's current changeset and the reverse mapping; when a changeset has several git commits (an import and an export), the one that exists in this git repository and is an ancestor of the current tip is chosen. A branch that is only imported with `--all-refs` has no ref, so an unmoved tip is recognised by its forward mapping and skipped. `plan_import` (10.10) reads only what follows it. A force-push (the new tip is not a descendant of the old one) is reported and that ref is not moved; the new history is still imported as unlanded changesets.
- **What the command does with the rest:** only `main` and `release/*` become refs by default; `--all-refs` imports other branches and commit-pointing tags as unlanded history; `--skip-unrepresentable` omits entries the model cannot hold (ADR 0069). All of it is in the report, including the omitted entries, the ignored refs and the rewritten ones.

## Why

Git needs a checkout, and a server should not be given one: adding git, repository paths and untrusted repository content to the server would enlarge its attack surface and its deployment requirements for no benefit when the importer already has the repository. The mapping is history metadata, so it belongs on the server with the rest of the metadata, and the small mapping operations keep it there without sending git objects across the wire.

## Consequences

- `gw import` needs a version 4 server. It says so before importing anything if the mapping operations are unavailable.
- A server-side importer can be added later (for example an operator-run job with a mounted repository) without changing where the mapping lives; it would call the same store trait.
- The report is the migration record: it says exactly which refs moved, which were ignored, which were rewritten, and which entries were omitted.
- The import writes unlanded changesets before refs move; garbage collection's retention (ADR 0055) must outlast a long import or the operator must run it again.
- Moving refs needs `admin`, and recording mappings needs read and write everywhere; the migration guide (10.23) says so.

## Open

- Parallel blob upload and parallel commit creation (10.11) are not done; the client uploads each commit's new blobs in one batch and records mappings in batches.
- The report does not yet verify the imported trees (10.12).
