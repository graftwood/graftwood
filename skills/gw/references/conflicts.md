# Conflicts

Exit code 3 means: **the command did its work, and conflicts need a decision.** Nothing was lost.

## From `gw update`

`gw update` moves your base to a newer changeset and merges your local edits with what changed upstream, line by line. Files that merge cleanly just work. Where edits overlap:

- The file gets markers:
  ```
  <<<<<<< ours
  (your lines)
  =======
  (their lines)
  >>>>>>> theirs
  ```
- `gw status` lists it under `conflicts`, with a kind: `both modified`, `modified here, deleted there`, `deleted here, modified there`, `both added`, `changed on both sides, not text`.
- You cannot commit or update again until every conflict is resolved.

Resolve each one, in one of three ways:

```
gw resolve PATH --ours     # keep your version (or your deletion)
gw resolve PATH --theirs   # take the incoming version (or its deletion)
# or edit the file so no markers remain, then:
gw resolve PATH --done
```

`--done` is refused while markers remain, so you cannot resolve by accident. After the last one, `gw status` shows your merged work as ordinary changes, ready to commit.

For binary files and symlinks there are no markers: your file is left as it was. Pick a side with `--ours` or `--theirs`.

### Choosing a side

Read both versions before choosing. `gw diff` shows your side against the new base. The incoming side is the new base itself. When unsure, prefer the incoming version and reapply your intent on top of it: it is easier to redo a small edit than to reason about a mixed file.

## From landing

`gw land` or `gw commit --land` exits 3 with `outcome.result` of `conflicts` and the list of `paths`. In that case:

- `main` was **not** changed.
- Your commit exists (its ID was printed or is in `changeset`).
- Run `gw update` to bring in what landed, resolve any conflicts as above, then `gw commit -m "..." --land` again.

Do not repeat the same landing without changing anything: it will conflict again.

## From `gw rebase` and `gw revert`

They report `result: conflicts` with `paths` and exit 3, and change nothing. Resolve by updating first (`gw update`) or by reverting a smaller piece.

## Example

This block is run by the test suite.

```gw-session
$ gw checkout main work
$ cd work
$ echo "my edit" >> README.md
$ gw commit -m "My edit to the readme"
$ gw status
```
