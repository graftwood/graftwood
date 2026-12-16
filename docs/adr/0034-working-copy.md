# 0034: The working copy

Status: Proposed. Roadmap: 5.4 and 5.5. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **A `.gw` directory holds the state:** `config.toml` (server and repository) and `state.db`, a small SQLite database. SQLite gives transactions, so the state and the files cannot disagree after a crash in a way that is not noticed, and it handles hundreds of thousands of rows.
- **State records the base and, per tracked file, its blob, mode, size and modification time.** The blob and mode are what the base had. Size and time are what the file looked like on disk when it was written or last verified. A file whose stat matches is unchanged without being read. Only a file whose stat moved is hashed, and if its content is unchanged the stat is refreshed so the next look is cheap.
- **Modification time is a hint, never the answer.** A file modified within two seconds of when its stat was recorded is always read, because a second write in the same instant is invisible to the stat. "Modified" means the content hashes to a different blob or the mode changed.
- **Checkout is resumable and safe.** The base is recorded only when every file is in place, so an interrupted checkout is visibly unfinished and running it again finishes it. Files are written under a temporary name and renamed into place. A checkout refuses to write through a symlink or where a file stands in the way of a directory, so a repository cannot make it write outside the working copy.
- **Symlinks are tracked as their targets,** and are never followed. Other special files (sockets, pipes, devices) are reported as skipped and never tracked.
- **Untracked files are those not ignored** by `.gwignore` rules (ADR 0033). The `.gw` directory is never part of the work.

## Consequences
- A working copy created by an older `gw` whose state version differs is refused, never guessed at.
- Empty directories are not tracked, as in the repository itself.
