---
name: gw
description: Use whenever you work in a graftwood repository (a directory with a .gw folder, or a task that mentions gw, graftwood, changesets, landing, or a graftwood server). Teaches how to check out, edit, commit, land, update and recover with the `gw` command line without git habits.
---

# Working with graftwood using `gw`

graftwood is a centralized version control system. The server holds the repository and does the hard parts (creating changesets, merging, rebasing, answering history and blame). `gw` is a thin client: it fetches only what it needs and asks the server to change anything.

**Do not use git habits.** There is no `push`, no `pull`, no `add`, no `stash`, no local branches, no local commits. If you catch yourself typing `git`, stop and use the table below.

## The mental model in six lines

- A **changeset** is one unit of work: the files that changed relative to its parent, plus who and why. The server creates it when you commit.
- There is **no push**. `gw commit` creates a changeset on the server. Nothing else about the repository changes until you **land** it.
- **Landing** moves `main` to include your changeset. `gw commit --land` does both. Landing can find **conflicts** with work that landed after you started; then `main` is untouched and you decide what to do.
- The only long-lived names are `main` and release refs. For parallel work, make a second working copy, not a branch.
- Your working copy is **based on** one changeset (`@`). `gw update` moves the base, keeping your local edits, and merges them with incoming changes.
- **Conflicts are data**, not failures: the command did its work and exits 3. Nothing is lost: both versions are kept.

## The loop, every time

1. `gw --json status` first. Know what is changed before you touch anything.
2. Edit files normally.
3. `gw --json diff` to read your own change.
4. `gw --json commit -m "<why, in one line>" --land`.
5. Look at the exit code and the JSON `landed.result` (`landed`, `already_landed`, `conflicts`, `contended`).

Use `--json` for everything you parse. Check the **exit code** before reading anything else. `gw` never prompts and never waits, so a hang means the network, not a question.

## Exit codes in one breath

0 ok. 3 worked but **conflicts need a decision** (read `conflicts`/`paths`, do not retry blindly). 4 server unreachable or busy (safe to retry, nothing changed). 5 bad credentials (`GW_TOKEN`). 6 a name does not exist. 7 the working copy is not in a state for this (the `next` field says what to do). 2 you invoked it wrongly. 8 server too old. 1 anything else.

## Read the right reference

- Starting, committing, landing step by step: `references/workflow.md`
- Any exit code 3, or markers in a file: `references/conflicts.md`
- Something failed, a connection dropped, main moved, or a bad change landed: `references/recovery.md`
- Big repository, only part of it needed, ignoring files: `references/sparse-and-ignore.md`
- Reading `--json` output and exit codes precisely: `references/json.md`
- What the words mean (changeset, base, landing, first-parent history, derived data): `references/concepts.md`

## Things not to do

- Do not run `gw commit --land` again after exit 3. Resolve or change the work first.
- Do not edit inside `.gw/`. It is the client's bookkeeping.
- Do not delete a file with conflict markers still in it to "resolve" it: use `gw resolve PATH --ours` or `--theirs` (see `references/conflicts.md`).
- Do not guess revisions. A revision is `main`, a full 64-character changeset ID, or `@`. Run `gw refs` or `gw log` to find them.
- Do not hold more of the repository than you need: use `--sparse` when you only need some directories.
- Do not invent flags. `gw --help` and `gw <command> --help` list every one.
