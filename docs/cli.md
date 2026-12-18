# The `gw` command line

`gw` is the graftwood client. It never needs the whole repository: it fetches what a command needs, keeps a bounded cache, and asks the server to do anything that changes the repository. There is no `push`: committing creates a changeset on the server, and landing moves `main`.

## Setting up

A working copy remembers its server and repository, so inside one no flags are needed. To create one:

```
gw --server localhost:7878 --repo project checkout main work
cd work
```

Settings come from, highest first: flags (`--server`, `--repo`), the environment (`GW_SERVER`, `GW_REPO`, `GW_AUTHOR`, `GW_CA`, `GW_CACHE_DIR`, `GW_CACHE_MAX_MB`, `GW_TOKEN`), the working copy's `.gw/config.toml`, and `~/.config/graftwood/config.toml` (or `$GW_CONFIG`). A server is `host:port`, `tls://host:port` (needing `ca`, a PEM file of trusted authorities) or `unix:/path`. Reads of trees and blobs go through a daemon on the node (`GW_DAEMON` or `daemon`, found by itself at `$XDG_RUNTIME_DIR/graftwood/daemon.sock` or `/run/graftwood/daemon.sock` if it exists) and a regional cache (`GW_CACHE_TIER` or `cache_tier`) when there are any, nearest first, and fall back outward to the server when one is unavailable or sends something that fails verification. Writes and queries always go to the server. The access token is read from `GW_TOKEN` or from the file named by `token_file`, and is never printed.

## Revisions

A revision is a ref name such as `main`, a full 64-character changeset ID, or `@` (also `HEAD` and `base`) for the changeset the working copy is based on. Abbreviated IDs are not accepted.

## Commands

| Command | What it does |
|---|---|
| `gw checkout REV [DIR] [--sparse DIR]...` | Create a working copy. `--sparse` limits it to those directories and the files above them. |
| `gw status` | What changed: `M` modified, `A` added (not ignored), `D` deleted, plus conflicts. |
| `gw diff [PATH...]` | The changes as a unified diff. |
| `gw restore PATH...` | Discard edits and bring back deleted files, putting them as in the base. New files are never touched. |
| `gw log [PATH] [--rev REV] [-n N]` | History of the line from REV (default `@`), or of one path. |
| `gw blame PATH [--rev REV]` | Which changeset introduced each line. |
| `gw commit -m MSG [PATH...] [--land] [--allow-empty]` | Create a changeset from the changes (or only PATH...). `--land` also moves `main` to include it. |
| `gw update [REV]` | Move the working copy to REV (default `main`), keeping local changes. |
| `gw resolve PATH [--ours\|--theirs\|--done]` | Settle a conflict left by `update`. `--done` (the default) says the file has been edited and has no markers left. |
| `gw land [REV] [--target REF]` | Move `main` (or REF) to include REV (default `@`). |
| `gw rebase [ONTO]` | Replay the base onto ONTO (default `main`) on the server, then update to it. |
| `gw revert REV [--onto REV]` | Create a changeset that undoes REV on top of `main`. Land it with `gw land`. |
| `gw mount [REV] [--port N]` | Serve a read-only virtual checkout of REV over loopback NFS, and print the command that mounts it. Files are fetched only when read. Mounting needs the privileges `mount` always needs. |
| `gw compare BASE HEAD [--patch]` | What HEAD changed since it left BASE, against their merge base. Needs no working copy. |
| `gw merge-base A B` | The best common ancestor(s) of two revisions. Needs no working copy. |
| `gw is-ancestor A B` | Whether A is part of B's history. Needs no working copy. |
| `gw search PATTERN [--rev REV] [-i] [-n N]` | Files at REV whose paths match a glob (`*` within a directory, `**` across them). |
| `gw refs` | List refs. |
| `gw import [PATH] [--remote URL] [--all-refs] [--skip-unrepresentable] [--max-blob-bytes N]` | Import a git repository's history, or fetch `--remote` into a temporary mirror first. `main` and `release/*` branches become refs; other branches and tags are reported (and imported as unlanded history with `--all-refs`). Entries the model cannot hold, including blobs over the limit, fail the import unless `--skip-unrepresentable` omits and reports them; set `--max-blob-bytes` to the server's `limits.max_blob_bytes` when it is configured lower. The report also lists converted metadata, case-colliding paths, LFS pointers, rewritten refs and refs it may not move. Moving refs needs `admin`; recording mappings needs read and write everywhere. |
| `gw export PATH [--ref NAME] [--init]` | Write the history to a git repository (creating it with `--init`). `main` and `release/*` become branches; committer is the author, timezone is UTC, and object IDs are new (ADR 0073). Needs read access to the whole repository (ADR 0075). |
| `gw verify-import PATH [--all-refs] [--every N] [--content N] [--blame N]` | Compare the imported history with git: parents, the diff at every commit, the tree every Nth commit, the content of N files per tree, and blame for N files at each tip. Exits 1 if anything differs. |
| `gw sparse list\|set DIR...\|add DIR...` | See or change which directories the working copy holds. |
| `gw schema` | Print, as JSON, the shape of `--json` output and the exit codes. |

Global flags: `--json`, `-C DIR` (run as if started in DIR), `--server`, `--repo`.

Ignored files are listed in `.gwignore` (gitignore syntax: `*`, `?`, `**`, a trailing `/` for directories, `!` to bring a file back). The `.gw` directory is always ignored. Ignoring only hides files that are not tracked. Name an ignored file in `gw commit PATH` to commit it on purpose.

## Without a working copy (CI)

A job that only needs to ask a question does not check anything out: `log`, `blame`, `refs`, `compare`, `merge-base`, `is-ancestor` and `search` run in any directory given `--server` and `--repo` (or `GW_SERVER` and `GW_REPO`), name revisions as refs or full changeset IDs, and write nothing next to them. See `docs/ci.md`.

## Conflicts

`gw update` merges your local changes with incoming ones line by line. Where they overlap, the file gets conflict markers and is listed as a conflict; the command exits 3. A working copy with conflicts cannot commit or update until each is resolved: edit the file and `gw resolve PATH`, or take a side with `--ours` or `--theirs`. Nothing is lost: both versions are kept.

`gw land` (and `gw commit --land`) can also find conflicts with what has landed since. It reports the paths and exits 3, leaving `main` untouched.

## For programs

Everything above is also available as JSON: add `--json` and stdout is exactly one JSON document, for successes and failures alike. `gw` never prompts and never waits for input.

Every document has `"schema"` (the version of this format, currently 1) and `"command"`. New fields may be added at any time without changing the schema number, so ignore fields you do not know. `gw schema` prints the fields and types of every command's output.

Failures look like this, with the same exit code the process returns:

```json
{"schema": 1, "error": {"kind": "not_found", "exit_code": 6, "message": "there is no ref nope", "next": "`gw refs` lists the refs"}}
```

| Exit | Meaning | What to do |
|---|---|---|
| 0 | Success | |
| 1 | `failed`: anything not below | Read the message. |
| 2 | `usage`: the command line or configuration is wrong | Fix the invocation. `next` says what is missing. |
| 3 | The work was done, but conflicts need a decision | Look at `conflicts` or `paths` in the output, then `gw resolve`, or change the work and try again. |
| 4 | `unavailable`: the server cannot be reached or is busy, or you are over a rate limit | Try again. Nothing was changed. |
| 5 | `unauthorized`: credentials refused, or the caller may not do this (access denied by the permission policy) | Set `GW_TOKEN`, or ask for access to the path. |
| 6 | `not_found`: a ref, changeset, file or path does not exist | Check the name. |
| 7 | `working_copy`: not a working copy, unresolved conflicts, or nothing to commit | `next` says which. |
| 8 | `unsupported`: the server is too old for this | Upgrade the server. |

Clap's own usage errors (an unknown flag, a missing argument) are printed as text with exit code 2 even with `--json`.

## The agent skill

`skills/gw/` holds a skill that teaches an agent to use `gw` well (the mental model, the safe workflow, recovery for each exit code). It is compiled into `gw`:

```
gw skill install            # into ~/.claude/skills/gw
gw skill install --project  # into .claude/skills/gw of the working copy
gw skill install --to DIR   # into any skills directory
gw skill print              # one document, for agents that read a single instruction file
```

An install records the version that wrote it. A copy from another version of `gw` is replaced. A copy that was edited, or that gw did not write, is left alone unless `--force` is given.
