---
name: roadmap
description: Update ROADMAP.md when work finishes or scope changes. Use after completing a task, starting a phase, adding or splitting tasks, or when the user asks where the project stands or what is next.
---

# Maintaining ROADMAP.md

`ROADMAP.md` is the source of truth for progress. Task IDs (`3.4`) are stable. Never renumber, and never reuse a retired ID.

## Marking progress
- `[ ]` not started, `[~]` in progress, `[x]` done.
- Mark `[x]` only when the task's work is merged and its checks pass (`cargo fmt --check`, `cargo clippy --all-targets`, `cargo test`). If it is partly done, use `[~]` and say what remains in the task line.
- Put the commit short hash or PR after a finished task, for example `- [x] 1.1 Hashing module (abc1234)`.
- Reference task IDs in commit messages (`1.1: add hashing module`).

## When a phase finishes
Check its **Exit criteria** line against reality, not against the checkboxes alone. Report which criteria are met. If the checkboxes are done but a criterion is not, say so and add a task for the gap.

## Changing scope
- New work discovered mid-phase: add a task at the end of the right phase with the next free ID.
- A task too large: split it into sub-IDs (`3.4a`, `3.4b`) and keep the original line as a heading.
- Dropped work: leave the line, mark it `[-]` and add the reason. Do not delete it.
- A decision needed first: add or link an ADR (see the `adr` skill) and list it under **Depends**.

## Answering "where are we / what's next"
Report the current phase, tasks done and in progress, the next tasks whose **Depends** are all met, and any open design decisions blocking them. Read the file, do not answer from memory.

Keep edits to `ROADMAP.md` small and in the same change as the work they describe.
