# 0017: Merge granularity and how conflicts are represented

Status: Accepted, in part superseded by ADR 0059 (conflicts in a deleted directory are reported at the file, not the directory). Roadmap: 3.13. Proposed while building Phase 3 and accepted after review.

## Decision
- **The file is the unit of merging.** Two trees that grew from a common base are combined name by name. If only one side differs from the base, that side wins. If both are the same, that is the result. If both are directories, they merge recursively. Anything else is a conflict. The server does not look inside files, so two edits to different lines of one file still conflict.
- **A mode change counts as a change to the file.** A change to the executable bit on one side and to the content on the other is a conflict.
- **Conflicts are data, never stored.** A merge returns the list of conflicts, each with the base, ours and theirs entries, sorted by path. The server never writes a conflicted tree or changeset, so every changeset in the log is clean and every tree is a real tree.
- **A conflict is reported at the highest path where the sides cannot be reconciled.** If one side deletes a directory that the other changed, the conflict is at the directory, not at each file inside it.
- **Every conflict is listed**, not just the first, so a caller can resolve them in one pass.
- **Trees with no common base** (unrelated histories) merge from the empty tree, so the same name created differently on both sides is an add/add conflict.
- **Merging is symmetric.** Swapping the two sides gives the same merged tree, or the same conflicts with the two sides swapped.

## Why
Content-level merging needs a diff algorithm, a text/binary distinction and conflict markers, none of which the data model has (ADR 0010). It is also the part most likely to be done better by the caller: Scion's model expects a person or an agent to resolve conflicts, and that works the same whatever granularity the server reports at. Keeping conflicts out of storage avoids a second kind of tree and changeset that every reader would have to handle.

## Consequences
- Some merges that git resolves automatically will be conflicts here. For the agent-scale workflow, where changes mostly touch different files, that is rare, and the resolution is a normal changeset.
- A resolution is an ordinary changeset created with the usual API, with its two parents as the merge parents. Nothing special is needed to represent a resolved merge.
- A future content merge would be an addition to the merge step (try to combine two edits to one file) that turns some conflicts into clean results. It would not change this representation.

## Open
How a merge picks a base when there are several (histories that have merged each other) is decided where merges are made, in task 3.14.
