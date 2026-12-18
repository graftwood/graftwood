# Example automations

Two programs built on the server's API and nothing else. Neither needs a checkout, a clone or any local state, which is the point: the server answers questions about history and does the work, so a CI job can bisect a regression or undo a bad change from an empty container. They read `GW_SERVER`, `GW_REPO` and `GW_TOKEN` as `gw` does.

## `graftwood-bisect`: find the change that broke it

```
graftwood-bisect --good LAST_KNOWN_GOOD --bad main -- ./run-the-test.sh
```

Revisions are ref names or full changeset IDs. The server lists the changesets on `--bad`'s first-parent line after `--good`, and the program asks the command about the ones in the middle: with `n` changesets about `log2(n)` runs, so a thousand changesets take about ten. The command runs once per step with `GW_REV` set to the changeset to test, and answers as `git bisect run` does: exit 0 for good, 125 to skip a changeset that cannot be tested (it does not build), 1 to 124 and 126 or 127 for bad, and anything else, such as a crash, stops the search. The command is what checks the revision out (for instance `gw checkout "$GW_REV" work`) if the test needs files.

It first tests `--good` and `--bad`, so a mistaken range is caught after two runs (`--no-verify` skips that). The answer is one JSON document: `{"result": "first_bad", "changeset": ..., "author": ..., "message": ..., "tests": N}`. If skipped changesets make the answer uncertain it says `ambiguous` and lists the candidates, oldest first, and exits 1. `--good` must be on `--bad`'s first-parent line: bisect a branch that changes land on one at a time, as they do on `main`.

## `graftwood-autorevert`: undo a change that broke the branch

```
graftwood-autorevert --target CHANGESET [--branch main] [--message TEXT] [--dry-run]
```

The server reverts the change against where the branch is now, checks that it applies cleanly, and lands the revert, which is the same revert-and-land that `gw revert` and `gw land` do by hand. The program refuses, and changes nothing, when the change is not part of the branch's history (`not_on_branch`), when later changes touch what it changed (`conflicts`, with the paths), or when there is nothing to undo. `--dry-run` makes the revert changeset and stops before landing it. Output is one JSON document with a `result`; the exit status is 0 if a revert was made, 1 if not, 2 for bad arguments and 4 if the server was unreachable or landing kept losing races (try again).

Run together, they are the loop a post-merge CI wants: a failing run on `main` bisects to the change that broke it, and the same job reverts that change.
