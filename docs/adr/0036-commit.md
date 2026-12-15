# 0036: Committing from a working copy

Status: Proposed. Roadmap: 5.8. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **A commit is the working copy's difference from its base,** including new files that are not ignored. The client reads each changed file once, asks the server which of the blobs it lacks, uploads those, and asks the server to create a changeset with the base as its parent. Nothing is pushed and nothing is landed: the changeset exists on the server and nothing else about the repository changes (ADR 0018 covers landing).
- **Partial commits** name files or directories. Everything else stays a change against the new base. Naming an ignored file adds it, which is the one way to commit such a file.
- **A commit that may have been lost can be repeated.** A changeset's identity includes its timestamp, so the timestamp of an attempt is remembered together with a digest of what it contained. A repeat of the same commit reuses it and the server returns the same changeset (ADR 0016). A different commit gets a fresh timestamp.
- **The working copy moves to the new changeset only after the server has created it** and the new tree is known, in one database transaction, so a failure leaves it based on the old changeset with its changes intact.
- **A file that changes while it is being committed is not committed wrongly:** the content uploaded must hash to what the change names, or the commit stops and asks for a repeat.
- **Refusals:** nothing to commit (unless asked), an empty message, and unresolved conflicts from an update.

## Consequences
- A working copy based on an old changeset can still commit. Landing deals with a main that has moved (rebasing and conflicts as data, ADRs 0017 and 0018).
