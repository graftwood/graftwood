# The commands

Every command exits `0` on success. On any failure it prints `gw: <message>` to
standard error, exits `1`, and, unless the message says otherwise, has changed
nothing. Commands that work on a working copy take `--dir DIR` (default: the
current directory). Every command takes `--server URL`, which defaults to the
`GRAFTWOOD_SERVER` environment variable, then to `http://127.0.0.1:7878`.

## Reading

### `gw status [--dir DIR] [--verbose]`

Lists what a commit would record, one `<letter> <path>` line per path, sorted by
path: `A` for a new file, `M` for a changed one, `D` for one that is gone. Prints
nothing when the working copy is clean. It does not contact the server. With
`--verbose` a last line starting `# ` says how the tree was examined.

```sh
gw status
gw status --dir ./api --verbose
```

### `gw log [FROM] [--until REF] [--path PATH]`

Prints first-parent history, newest first, one `<id> <subject>` line per changeset.
`FROM` is a changeset id or a ref name, `main` by default. `--path` keeps only the
changesets that changed that file or anything under that directory.

```sh
gw log
gw log main --path services/api
```

### `gw diff FROM TO [--path PATH]...`

Prints the changes between two snapshots, one line per path: `U <path>` for a file
that was added or changed, `D <path>` for one that was deleted. `FROM` and `TO` are
changeset ids or ref names. `--path` may be repeated.

```sh
gw diff main main --path docs
```

## Starting a working copy

### `gw clone DEST [--ref REF] [--path PATH]`

Fetches a snapshot into `DEST`, which must be absent or empty. With `--path` it
fetches only that directory (or file); `status`, `commit`, and `update` then work
within it. Prints `cloned <n> files of <id> into <DEST>`.

```sh
gw clone ./whole
gw clone ./api --path services/api --ref main
```

## Changing

### `gw commit -m MESSAGE [--dir DIR] [--author NAME]`

Records every change in the working copy as one changeset and lands it on the
ref. If another writer landed first, the server rebases the change onto theirs and
`gw` applies what they changed to your working copy. Prints one of the lines shown in
`SKILL.md`. Fails with `nothing to commit` when `gw status` would print nothing.

```sh
gw commit -m "Fix the retry loop"
```

### `gw update [--dir DIR]`

Brings the working copy to the ref's tip. Edits of yours that do not touch a path
the ref changed are kept. Prints `Already up to date`, or `updated <n> changes to
<id>`. Fails, writing nothing, when a path the ref changed also has a local change.

```sh
gw update
```

## Moving refs

These work on the server's history, not on a working copy. An agent doing
ordinary work does not need them.

### `gw rebase CHANGESET ONTO`

Replays a changeset onto another and prints the id of the result.

### `gw land CHANGESET [--ref REF]`

Moves a ref to include a changeset, rebasing after every lost race.

### `gw revert CHANGESET [--ref REF] [-m MESSAGE]`

Undoes a changeset on top of the ref's tip and lands the result.

```sh
gw revert 3f2a --ref main -m "Back out the cache change"
```

## The skill itself

### `gw skill print [FILE]`

Prints a file of this skill, `SKILL.md` by default, as built into this `gw`.

### `gw skill install [--dir DIR] [--force]`

Writes the skill to `DIR/graftwood` (default `.claude/skills`). Refuses, writing
nothing, when a file there differs, unless `--force`.

```sh
gw skill print references/recovery.md
```
