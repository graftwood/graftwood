# When `gw` refuses

Every refusal below changed nothing unless it says otherwise, so reading the
message and doing the one step is safe. The error's name is in backticks; the
message `gw` prints is quoted under it, with ids and numbers as examples.

The two commonest refusals, `UpdateConflict` and `CommitConflict`, have the same
recovery, and `gw` has no command to drop a local change to one path, so read
[the fresh-clone recipe](#the-fresh-clone-recipe) first.

| It prints | It means | The next step |
| --- | --- | --- |
| `cannot update: local changes collide…` (`UpdateConflict`) | the ref changed a path that you also changed; nothing was written | the restore recipe (the fresh-clone recipe also works) |
| `cannot land <id>: … path conflicts…` (`CommitConflict`) | another writer changed the same lines of a path you changed, or deleted it, or it is not a text file (edits to different lines of a text file merge on their own); the ref and your files are untouched | the fresh-clone recipe |
| `… name the same file on this filesystem…` (`PathCollision`) | two paths differ only in case, and this filesystem cannot keep both | clone only the directory you need with `--path`, or ask for one path to be renamed |
| `nothing to commit` (`NothingToCommit`) | no change since the last commit | you are done; do not create an empty change |
| `answered 409 RefConflict` | the ref kept moving while landing | run the same `gw commit` again |
| `request to <url> failed` (`Request`) | `gw` could not reach the server | check `GRAFTWOOD_SERVER` and that the server is up, then run the command again; do not fall back to git |
| `is not a gw working copy` (`NotAWorkingCopy`) | the directory has no `.gw/state` | pass `--dir` for the right directory, or clone one |
| `already holds a working copy or other files` (`AlreadyExists`) | `gw clone` needs an absent or empty directory | clone into another directory; do not delete files you did not make |
| `refusing to write <path>` (`UnsafePath`) | the repository holds a path that would be written through a symlink or into `.gw/` | stop and report the path; do not work around it |
| `corrupt working-copy state` (`BadState`) | `.gw/state` is damaged | the fresh-clone recipe; never repair `.gw/` by hand |
| `… is plain http to a host that is not this machine…` (`InsecureUrl`) | the server URL is `http://` and not this machine, so it would cross a network unencrypted | use the server's `https://` URL; pass `--allow-insecure-http` only if the person who set up the server says the network is trusted |
| `cannot use CA file…` (`BadCaFile`) | `--ca-file` or `GRAFTWOOD_CA_FILE` names a file that is missing or holds no certificate | fix the path; do not turn verification off, there is no such option |
| `answered 401 Unauthenticated` (`Unauthenticated`) | the server requires a token and `gw` sent none, or one it does not accept: it is missing, wrong, expired, or revoked | ask the person who runs the server for a token, then `gw login < token-file` (or set `GRAFTWOOD_TOKEN` and `GRAFTWOOD_SERVER` together); never paste a token into a command line, a file in the repository, or a commit message |
| `answered 403 PermissionDenied` (`PermissionDenied`) | your token is valid and may not do this: the message says the scope it needs (`read`, `write`, `land:REF`) or that its path limit does not cover a path | stop and report what the message says; ask the person who issued the token for the scope you need; do not look for another token |
| `credentials file …` (`Credentials`) | the file `gw login` keeps tokens in is readable by other users, damaged, or cannot be written; no token was sent | `chmod 600` the file it names, or remove it and `gw login` again |
| `… cannot be the remote…` (`BadRemote`) | `gw remote set` or `gw clone URL` was given something that is not an `http://`, `https://`, or `unix:` address, or a URL with a user name or password | give the server's plain URL; credentials never go in it |
| `cannot record … as agent context…` (`BadMetadata`) | a `--meta` argument (or a `GRAFTWOOD_AGENT_*` value) is not `agent.KEY=VALUE`, or its value is over 256 bytes or has a newline; nothing was committed | fix the argument; a value is a short identifier such as a model name or session id, never prompt text |
| `--json is not supported by …` (`JsonUnsupported`) | `--json` was given to a command that has no JSON form; nothing was done | run it without `--json`; every command takes it except `gw git` and `gw skill` |
| `nothing to restore at …` (`NothingToRestore`) | `gw restore` was given a path that is neither a tracked file (or directory) nor a local file; nothing was written for any path | check the spelling with `gw status`, and name paths relative to the working copy |
| `… does not hold this working copy's history…` (`WrongRepository`) | the working copy's remote now names a different repository than the one it was made from; nothing was sent but the question | `gw remote` to see where it points, and `gw remote set` the right URL, or clone again from the right server |
| `server speaks protocol…` (`IncompatibleProtocol`) | this `gw` is too old or too new for the server | install a matching `gw`; nothing in the repository is wrong |
| `answered 404 NotFound` (`NotFound`) | the ref, changeset, or path does not exist | check the name with `gw log` |

## The restore recipe

Used when `gw update` refuses because a path changed on both sides. It drops your change to
the paths the message names, takes in the update, and leaves every other edit where it is.
`gw restore` does not keep what it drops, so the first step matters.

1. Copy each conflicting file (the message names them) to a directory outside the working copy.
2. `gw restore` those paths, and only those. It prints `restored <path>` for each.
3. `gw update`. It now takes in the other writer's change.
4. Open each restored file. It has their change. Apply your edit to *that*, by hand, not by
   copying your old file over it.
5. `gw status` lists your edits, including the ones you never touched. Commit.

```sh
gw restore README.md
gw update
gw status
gw commit -m "Handle empty request bodies"
```

```output
restored README.md
```

`gw restore` takes files or directories, relative to the working copy. It writes nothing at
all when any path names nothing it can restore (`NothingToRestore`), and a path you added
locally is removed, not restored. For a `CommitConflict`, whose ref has moved on without your
working copy, use the fresh-clone recipe.

## The fresh-clone recipe

Used when a path changed on both sides. The files you edited are not lost, and
neither are theirs: the point is to put your intended edit on top of their new
content, and only you can say what that means for the file.

1. Copy each file you edited to a directory outside the working copy.
2. Clone the ref again into a new directory, narrowing with `--path` if you can.
3. Open the fresh copy's version of each file. It already has the other writer's
   change. Apply your edit to *that*, by hand, not by copying your old file over it.
4. Run `gw status` in the fresh copy: it lists exactly your edits and nothing else.
5. Commit from the fresh copy. Abandon the old working copy.

```sh
gw clone ./fresh --path services/api
gw status --dir ./fresh
gw commit -m "Handle empty request bodies" --dir ./fresh
```

Do not delete the conflicting file and update again. Deleting a file is itself a
local change to that path, so the update refuses again, or, worse, your deletion
is committed.

With `gw --json` the same failure is one JSON object on standard error whose `code` is the name in
the table's parentheses, so a program can pick the recipe without reading the message.

## What the messages look like

An update refused:

```output
gw: cannot update: local changes collide with the ref's changes; 1 path conflicts: README.md
```

A commit refused (the id is the changeset that was created and left unreferenced):

```output
gw: cannot land <id>: 1 path conflicts: README.md; the changeset stays in the log, unreferenced
```

Two paths that differ only in case:

```output
gw: Upper.txt and upper.txt name the same file on this filesystem, which ignores case, so they cannot both be checked out
```

A landing that lost its race, and a server that is not there:

```output
gw: <url> answered 409 RefConflict: the ref moved while landing
gw: request to <url> failed: io: Connection refused (os error 61)
```

Nothing to commit, and a directory that is not a working copy:

```output
gw: nothing to commit
gw: <path> is not a gw working copy (no .gw/state)
gw: <path> already holds a working copy or other files
```
