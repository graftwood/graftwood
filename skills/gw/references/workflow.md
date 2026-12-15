# The workflow from start to landed

All paths in examples are illustrative. Add `--json` when you will parse the result.

## 1. Get a working copy

```
gw --server HOST:PORT --repo NAME checkout main work
cd work
```

The server and repository are remembered in `work/.gw/config.toml`, so later commands need no flags. For a large repository, take only what you need:

```
gw checkout main work --sparse src/api --sparse docs
```

## 2. See where you are

```
gw status
gw log -n 5
```

`status` shows `M` modified, `A` added, `D` deleted. A new file that is not ignored is added automatically by committing: there is no `add` step.

## 3. Edit, then read your own change

Edit files normally. Then:

```
gw diff
gw diff src/lib.rs
```

## 4. Commit and land

```
gw commit -m "Fix the off-by-one in range parsing" --land
```

Commit only part of the work with paths, and leave the rest as changes:

```
gw commit -m "Docs only" docs
```

Commit without landing, to keep a changeset aside:

```
gw commit -m "Experiment"
```

It prints the new changeset's ID. Land it later with `gw land <id>`.

## 5. Stay current

```
gw update
```

moves your base to the latest `main`, merging your uncommitted edits. If it exits 3, read `references/conflicts.md`.

## 6. Look things up

```
gw log src/lib.rs          # history of one path
gw blame src/lib.rs        # who introduced each line
gw refs                    # main and release refs
gw diff                    # your uncommitted change
```

## A complete session

This block is run by the test suite against a local server, so it stays true.

```gw-session
$ gw checkout main work
$ cd work
$ gw status
$ echo "a new line" >> README.md
$ gw status
$ gw diff
$ gw commit -m "Add a line to the readme" --land
$ gw log -n 3
$ gw blame README.md
$ gw status
```
