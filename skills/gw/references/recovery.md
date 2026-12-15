# Recovery

Start with the exit code, then the JSON `error.kind` and `error.next`. `next` names the step to take.

| Exit | What happened | Do this |
|---|---|---|
| 4 | The server could not be reached or is busy | Wait a moment and run the same command again. Nothing was changed. Check `--server` / `GW_SERVER` if it keeps failing. |
| 5 | Credentials refused | Set `GW_TOKEN` (or `token_file` in `.gw/config.toml`). Do not put the token in a file you commit. |
| 6 | A ref, changeset or path does not exist | Run `gw refs` or `gw log` to find the right name. IDs must be full 64 characters. |
| 7 | The working copy is not in a state for this | Read `next`. Typical: unresolved conflicts (`gw resolve`), nothing to commit (edit first), not inside a working copy (`cd`). |
| 2 | Wrong invocation or missing configuration | Fix the command or set the server and repository. |
| 8 | The server is too old for this command | Tell the user the server needs upgrading. Do not work around it. |

## A connection dropped in the middle

Run the same command again. Fetching resumes from what is cached, and a commit that may have been lost is safe to repeat: it produces the same changeset, never a duplicate. If you are unsure whether a commit happened, run `gw status` (clean and the base moved means it did) and `gw log -n 3`.

## `main` moved while you worked

That is normal. `gw update` brings it in. `gw commit --land` handles it for you when changes do not overlap, and exits 3 with the paths when they do (see `conflicts.md`).

## Undo a bad landing

Landed changesets are never rewritten. To undo one, create a changeset that reverses it and land that:

```
gw log -n 5                       # find the ID of the bad changeset
gw revert <id>                    # prints the new changeset's ID
gw land <new-id>
gw update
```

`gw revert` exits 3 with `paths` if later work depends on the change in a way it cannot reverse automatically. In that case make the reverting edit by hand and commit it.

## You committed to the wrong place

A commit is not on `main` until landed. If you committed without `--land`, simply do not land it. To discard it, update to `main`: your base moves back and the unlanded changeset is just an unreferenced ID.

## You edited the wrong files

`gw diff` shows exactly what you changed. Put files back as they are in the base with:

```
gw restore path/to/file
gw restore some/directory
```

It restores edited and deleted tracked files and never touches new files: delete those yourself.

## The working copy looks broken

`gw status` fails with exit 7 and a message about the state: the `.gw` directory was damaged or edited. Do not repair it by hand. Make a fresh working copy with `gw checkout main ../fresh` and move your uncommitted files across.
