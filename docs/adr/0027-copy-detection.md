# 0027: Copy and rename detection

Status: Proposed. Roadmap: 4.7. Chosen by Claude while building Phase 4, awaiting confirmation.

## Decision
- **Detected on the server, after the fact, as derived data** (`copies`, ADR 0023). A changeset records what changed, not where content came from, and clients may not say. For each changeset, the files it added are matched against its first parent's tree.
- **Renames:** an added file matches a file the same changeset deleted, by identical content or by at least 50% of lines in common (using the line matching of ADR 0026). Pairs are chosen best first, ties going to closer paths and then path order, so the result does not depend on the order changes were listed in. A source is used for one rename only.
- **Copies:** an added file identical to a file that still exists, if it is at least 16 bytes. Exact matches only: approximate matching against the whole tree would cost a comparison per file in the tree. When several originals match, the one with the same file name and then the longest shared directory prefix is named.
- **Bounded, and silent when bounded.** Line comparison is capped at 10,000 pairs and 256 KiB per file per changeset, and copy search at 20,000 files in the parent tree. Past a bound a file is simply not reported. A record is therefore always right, and a missing one means "not found".

## Why
Exact content identity covers the large majority of real moves and copies cheaply, and the similarity threshold covers moves with small edits. Heuristics that are bounded and deterministic are good enough for blame and history to follow content, and can be improved by a version bump of the type without touching changesets.

## Consequences
- Blame and path history do not yet follow renames across paths. The records exist so they can.
- Copying a file that was changed in the same changeset is a rename or an add, not a copy.
- Moving a directory with many files compares every added file with every deleted one, up to the bound, so a huge directory move may report only its exact renames.
