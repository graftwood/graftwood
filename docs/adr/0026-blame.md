# 0026: File blame

Status: Proposed. Roadmap: 4.6. Chosen by Claude while building Phase 4, awaiting confirmation.

## Decision
- **First-parent blame.** Blame follows the first-parent line, as path history does (ADR 0025). A merge is credited with the lines it brought in, because its stored changes are relative to its first parent. This is simpler and cheaper than blaming through every parent, and matches the history people read on `main`.
- **Derived, recursively.** The value for a changeset (`blame`, ADR 0023) holds the blame of each file the changeset wrote. It is computed from the nearest earlier changeset on the line that wrote the file (found with path history), by matching old lines to new ones. Matched lines keep their origin, the rest are credited to this changeset. Blame of a file at any changeset is the stored blame at the nearest changeset at or below it that wrote the file.
- **Runs, not lines.** A blame is a list of runs (origin, line in the origin's version, length), so a file untouched for years is a few entries however long it is.
- **Line matching is Myers' diff** after trimming common start and end lines. If the middle differs by more than 2,000 lines, the middle is not matched and its lines are credited to the new changeset. That can name a later changeset than strictly needed but never a wrong one.
- **Limits:** files over 4 MiB or 100,000 lines, or containing a NUL in the first 8 KiB, have no line blame and the result says `TooLarge` or `Binary`. A text file replacing such a file starts a fresh blame.

## Why
Computing blame per changeset fits the derived-data framework and the recursive definition in the design notes: a new changeset needs only its parent's stored blame and the files it wrote. Keying values by changeset (not by path) keeps the store interface unchanged.

## Consequences
- Deriving blame for a changeset that writes thousands of files computes all of them. Backfill and eager derivation pay that cost once.
- Moving a block of lines is a delete and an add, so the moved lines are credited to the moving changeset. Copy and rename tracking is task 4.7.
- Blame through side branches of a merge is not available. The side branch's own history is.
