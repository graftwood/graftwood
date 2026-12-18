# 0059: A deleted directory merges file by file

Status: Proposed. Roadmap: 8.7. Chosen by Claude while building Phase 8, awaiting confirmation. Partly supersedes ADR 0017.

## Context

The simulation (ADR 0058) landed disjoint work and was told it conflicted. One side had deleted the only file in `docs/`, so its tree had no `docs` entry at all, and the other had added `docs/new.md`. The three-way merge saw "deleted" against "changed" at the name `docs` and reported a conflict there, as ADR 0017 specified ("if one side deletes a directory that the other changed, the conflict is at the directory"). But the sides had touched different files. Landing and rebasing use this merge, so a changeset could be refused for no reason a user could act on, and it would have been the same in git terms: git has no directories and merges no such thing.

Trees cannot tell "deleted the directory" from "deleted every file in it", because a directory with no files does not exist.

## Decision

A side that has no entry for a name that is a directory on the other side, or in the base, is treated as having an empty directory there, and the two are merged file by file like any other pair of directories. The result has no `docs` entry if nothing is left in it. So:

- deleting the last file in a directory and adding another file beside it merges cleanly, in either order;
- deleting a directory and editing a file in it is still a conflict, now reported at the edited file (`d/x`, `DeleteModify`) rather than at the directory, because that is where the sides disagree;
- deleting a directory the other side left alone is still clean.

A file against a directory of the same name is still a conflict at that name.

## Consequences

- Fewer false conflicts for agents and CI landing at high rates in a monorepo, where directories empty and fill constantly.
- Conflict paths are more precise but a directory deletion that conflicts with several edits now lists each edited file.
- ADR 0017's other rules stand: the file is the unit, conflicts are data, nothing conflicted is stored.
