# 0025: Path history

Status: Proposed. Roadmap: 4.5. Chosen by Claude while building Phase 4, awaiting confirmation.

## Decision
- **The history of a path is the first-parent line's changesets that touched it**, newest first. A change touches a path if it is at the path, beneath it (for a directory), or at one of its parents (a file replacing a directory). A changeset stores its changes relative to its first parent, so on that line each changeset says everything that happened to the path at that step, and a merge shows what it brought in.
- **A derived index makes it fast** (`path-index`, ADR 0023): each changeset has a small bloom filter of the paths it touched, and filters for the unions over the 4, 16, 64 and 256 changesets below it, each with a pointer to where that stretch ends. A query jumps over any stretch whose filter rules the path out. Filters have no false negatives, so skipping is safe, and a false positive only means looking at the changesets in the stretch. Answers are exact whatever the filters say.
- **Queries use the index where it is stored and walk where it is not**, as with skip lists (ADR 0024), so they are correct on a repository that has not been indexed.
- **Paged with a cursor** holding only the next changeset to look at. A call examines at most `max_path_scan` changesets (default 100,000). If it reaches that before finding enough, it returns what it has and a cursor, possibly with no entries, so no single call can run unbounded.

## Why not store changed paths per directory?
A per-path index would answer queries in one lookup but costs space proportional to every path ever changed. Bloom filters cost a fixed size per changeset (about 2.5 KB with five levels) whatever the changeset's size, and give most of the speedup because most stretches of a monorepo's history never touch a given path.

## Consequences
- The 256-changeset level saturates on busy repositories and then rarely rules anything out. The lower levels still do. Sizes and levels are constants that can change with a version bump of the type.
- Only first-parent history is covered. History through every parent is not offered for paths.
