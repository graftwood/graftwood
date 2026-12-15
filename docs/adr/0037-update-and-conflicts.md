# 0037: Updating a working copy and conflicts in it

Status: Proposed. Roadmap: 5.9. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **The server computes the difference, the client applies it.** An update asks the server for the diff between the base and the target and applies each entry to the working copy with the user's changes in mind. The client never needs the full history.
- **Per file:** untouched files become the target's version. Files only the user changed are left alone. Files both changed are merged by lines (three-way, with the base as ancestor). Overlapping changes leave conflict markers in the file. A file one side changed and the other deleted, or both created differently, is also a conflict, and the user's version stays where it is.
- **Nothing is ever lost.** For each conflict the three versions are saved under `.gw/conflicts`, so a conflict can be settled by taking the user's side, the target's side, or by editing the file and saying it is done. Saying it is done is refused while markers remain.
- **The base moves even with conflicts.** The working copy is then based on the target, with the user's work (merged or conflicted) as local changes against it. Commits and further updates are blocked until the conflicts are resolved.
- **Idempotent.** Applying a file's difference again to a file that already has the target's content changes nothing, so an update interrupted by a lost connection or a file in the way is simply run again. The base moves only when the whole update has been applied, in one transaction.
- **A stat that cannot match.** Files left holding merged or conflicted content are recorded with a stat no file has, so the next status reads them instead of trusting a stat that would hide the difference.
- **Merging text only.** Content with a NUL in it, or a symlink, cannot be merged by lines and is a conflict without markers.
- **Line matching is the same one blame uses** (`graftwood_core::linediff`, moved there for this). Past two thousand differing lines it stops matching in the middle, which can only turn a merge into a conflict, never into a wrong merge.

## Consequences
- Conflicts in a working copy are separate from conflicts the server finds when landing or merging (ADR 0017), which are data on the server. Both end with someone choosing.
