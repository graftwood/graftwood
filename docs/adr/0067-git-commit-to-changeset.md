# 0067: How a git commit becomes a changeset

Status: Accepted. Roadmap: 10.1.

## Decision

- **One changeset per git commit**, created through the normal `CreateChangeset` path in topological order, so every parent is in the log before the child is created.
- **The diff is against the first parent.** A commit's changes are the difference between its first parent's tree and its own; a root commit diffs the empty tree and has no parents. This is the only diff a changeset can represent, and it is what `tree_at` materializes.
- **Every parent is kept, in git's order.** The first is the diff base and the rest are merge parents. A merge commit records the resolution it contains, not a diff against each parent; the other parents' diffs are not stored.
- **An empty commit becomes an empty changeset**, with no changes but its parents, author, message and timestamp. Dropping it would change ancestry, generation numbers and merge bases.
- **Modes map as git stores them:** `100644` to `Regular`, `100755` to `Executable`, `120000` to `Symlink`. Gitlinks and names or content the model cannot hold are the policy of ADR 0069 (task 10.3).
- **The author is `Name <email>` from the commit's author line**, kept as UTF-8 as git prints it; an absent or empty author becomes `unknown`. A changeset has one identity, so the committer is dropped.
- **The timestamp is the author time in seconds since the Unix epoch**, timezone dropped. The committer time is dropped.
- **The message is the commit message verbatim as UTF-8**, including a trailing newline. Converting messages that declare another encoding is task 10.3.
- **Deliberately lost:** committer identity and time, the author's timezone, signatures, encoding headers, notes, grafts and replace refs, non-first-parent diffs, and git-specific headers. Branch names other than `main` and `release/*` are not refs (task 10.9).
- **A re-import is idempotent through the SHA mapping, not through the changeset ID.** Identical commits produce identical changesets if the author string and message bytes are unchanged; a re-encoded message or a changed author line produces a different ID. Task 10.2's mapping is what makes incremental import and export line up.
- **git SHAs are never reproduced by a round trip.** Export (tasks 10.14 to 10.18) writes identical trees and the metadata a changeset holds, but a git commit also needs a committer, a timezone and optionally a signature that were not kept, so export produces new commits. The mapping records which git commit a changeset came from.

## Why

The changeset model stores a delta against one parent, and merging, rebasing and blame all read it that way, so the first-parent diff is the only faithful translation. Keeping all parents in order preserves merge topology for history and export. Empty changesets are kept because ancestry is data: an import that dropped them would report different merge bases and a different first-parent history than git. The lost fields are a consequence of the data model, and inventing values for them on export would make the round trip look lossless when it is not.

## Consequences

- Import writes every reachable commit, including commits no ref names, as unlanded changesets. Task 10.9 decides which refs move and task 10.10 decides incremental behavior and retention.
- Verification (task 10.12) compares trees and first-parent history at every commit, not commit IDs.
- The migration guide (task 10.23) carries the table of what is lost and kept.
- Round-trip tests (task 10.22) compare trees at every commit, never SHAs.

## Open

- The unrepresentable-content policy: task 10.3.
- Whether tags and non-main branches become refs or remain unlanded: tasks 10.9 and 10.17.
- How much original git commit data is retained to reproduce identity: task 10.16.
