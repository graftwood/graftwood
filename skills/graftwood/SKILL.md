---
name: graftwood
description: Work in a Graftwood repository with the `gw` command: clone one
  directory, edit, commit, and recover when a commit or update is refused. Use
  when a directory has a `.gw/` folder, when `gw` is on the PATH, or when the
  task names Graftwood.
---

# Working in a Graftwood repository

Graftwood is source control for very large repositories that many writers, human
and agent, change at once. You use it through the `gw` command. It is not git: there
is no staging area, no stash, no local branch, and no `git pull --rebase`. `gw`
does the equivalent of those for you, as described below.

Requires gw 0.2.10 or later (`gw restore`, `--json`, `--meta`, `gw show`, `gw blame`, and `gw login` are newer than 0.2.2). Run `gw version`; if it is older than that, run
`gw skill print` to read the skill that matches the `gw` you have.

## Is this a Graftwood working copy?

A directory is a working copy when it has a `.gw/` folder. Never edit, delete, or
copy anything under `.gw/`: it holds the state `gw` compares your files against,
and damaging it makes `gw` see every file as changed. Do not run `git` commands in
a working copy; if the directory also has a `.git/`, that is a different system and
`gw` does not read it (see [git](references/git.md) for the one place they meet).

## The loop

1. **Orient.** `gw status` lists what a commit would record, one line per path, and
   does not contact the server. `gw log` shows history and `gw diff` shows what
   changed between two snapshots.
2. **Start narrow.** Most tasks need one directory, not the whole tree. Fetch just
   that directory into a new working copy.
3. **Edit** with ordinary tools. Files are plain files.
4. **Check** with `gw status` that exactly the files you meant to change are listed.
5. **Commit.** `gw commit -m "<message>"` records every change in the working copy
   and lands it on the ref. As an agent, say so: set `GRAFTWOOD_AGENT_MODEL` and
   `GRAFTWOOD_AGENT_SESSION` (or pass `--meta agent.model=...`); see [commands](references/commands.md).
6. **Stay current.** `gw update` brings the working copy to the ref's tip and keeps
   your edits that do not collide with what changed.

```sh
gw clone --path services/api ./api
gw status --dir ./api
gw commit -m "Handle empty request bodies" --dir ./api
gw update --dir ./api
```

Without `--dir`, a command works on the current directory. The server comes from
`--server` or the `GRAFTWOOD_SERVER` environment variable, else from the working copy's
remote (`gw remote` shows it); a failure to connect is not a reason to fall back to git.

## Reading what a commit says

```output
committed 1 changes as <id>
```

The change is on the ref. Nothing else to do.

```output
committed 1 changes as <id>, landed as <id> with 2 changes from others
```

Another writer landed first, and `gw` put your change on top of theirs. This is
success. Your working copy now also holds those other changes, so a file you did not
touch may have changed under you. Look at it with `gw status` and `gw log`
before continuing.

```output
gw: nothing to commit
```

You changed nothing since the last commit. You are done; do not make a change just
to have one.

## When something is refused

A refusal names an error, and each error has one next step in
[recovery](references/recovery.md). Read it before improvising: the common
improvisations (deleting the file that "conflicts", editing `.gw/`, switching to
`git`) turn a refusal that wrote nothing into damage.

The commands, with their arguments, outputs, and exit status, are in
[commands](references/commands.md).
