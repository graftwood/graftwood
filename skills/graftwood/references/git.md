# `gw git`: moving history to and from git

Only for a repository that also lives in git. Everything else in this skill works
without it. `gw git` runs the `git` binary (2.30 or later) to read and write a git
repository, and needs no working copy.

## Import: git into Graftwood

```sh
gw git import ../project --ref main
```

Reads the branch `HEAD` is on, or the one named with `--branch`, follows its first
parents, and creates one changeset per commit on the ref. It never writes to the git
repository. Run it again and it imports only the commits that are new.

```output
imported 2 changesets from 2 commits into main, now at <id>
```

Things to know before importing:

- **The Graftwood repository must be empty.** A repository holds exactly one root
  changeset, so an import cannot go on top of history that was made with `gw`:
  it fails with `RepositoryNotEmpty` and writes nothing.

  ```output
  gw: the repository already has a root changeset, so a git import cannot create one
  ```

- Merge commits become one changeset holding what they changed against their first
  parent; the side branch's own commits are not imported.
- Submodules, paths that are not valid UTF-8, and files that are too large are
  counted and listed, never dropped silently. `--strict` makes any of them a failure
  before anything is written, and `--dry-run` reads everything and writes nothing.
- If someone landed a native change on the import ref, the import will not guess
  where to continue (`NotAnImportRef`); if the git branch was rewritten it stops
  (`Diverged`). Both write nothing. Import into a new ref to start over.
- The exception: a ref whose tip you exported with `gw git export`, and whose branch took
  git commits since. The export's notes name the commit the tip became, so `gw git import`
  continues after it, with the new commits as changesets on top of the tip. If the ref has moved on
  since the export, or the branch was never exported from it, it is still `NotAnImportRef`.

## Export: Graftwood into git

```sh
gw git export ../mirror.git --init
```

Writes the ref's first-parent history into a git repository as one commit per
changeset, on a branch called `graftwood/<ref>` (change it with `--branch`).
`--init` creates a bare repository when the path does not exist. It touches only
objects, that branch, and `refs/notes/graftwood`, never the working tree or `HEAD`,
and it only moves the branch forward.

```output
exported 2 changesets: 2 built, 0 reused to graftwood/main, now at <sha>
```

Run again, it adds only what is new; with nothing new it says so and writes nothing:

```output
graftwood/main is up to date with main at <sha>
```

The commit ids are a function of the changeset, so history that was imported from git
comes back out with the same ids. `git log --notes=graftwood` shows which changeset
each commit came from. If someone commits to the exported branch in git, export stops
with `ExportDiverged` and writes nothing; export to another branch instead. Pushing
the branch is up to you; `gw` never pushes.

The git commands to inspect the result are for the git repository, not for a working
copy:

```text
git -C ../mirror.git log --notes=graftwood graftwood/main
```
