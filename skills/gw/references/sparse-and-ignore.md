# Sparse checkouts and ignore rules

## Sparse: hold only part of a large repository

```
gw checkout main work --sparse services/billing --sparse docs
```

You get everything under `services/billing` and `docs`, plus the files that sit directly in each directory above them (so the repository's `README`, build files and so on are always there). The rest is never downloaded.

Change the set later:

```
gw sparse list
gw sparse add services/payments
gw sparse set docs            # replace the whole set
gw sparse set                 # no directories means everything
```

Narrowing is refused (exit 7) if it would throw away your uncommitted edits. Commit or revert them first.

Commits from a sparse working copy contain only what you changed. Everything outside the set is carried over untouched by the server, so you cannot damage files you do not hold.

A file you create outside the sparse set is just a new file: it shows as `A` in `gw status`.

## Ignore: files that should not be committed

Put patterns in `.gwignore` (at the top, or in any directory, applying below it):

```
build/
*.log
!keep.log
```

- A name without a slash matches at any depth. A slash in the middle anchors the pattern to that directory.
- A trailing `/` matches directories only.
- `**` matches any number of directories.
- `!` brings back something an earlier pattern ignored. Nothing inside an ignored directory can be brought back.

Ignored files do not show in `gw status` and are not committed. Tracked files are never affected by ignore rules. To commit an ignored file on purpose, name it: `gw commit -m "..." path/to/file.cfg`.

`.gwignore` itself is a normal file: commit it so everyone shares the rules.

## Browsing without downloading: `gw mount`

`gw mount main` serves a read-only view of a revision over loopback NFS and prints the command that mounts it. Nothing is downloaded until something is read. It is for a person who wants to look around a huge repository. Mounting needs administrator privileges, so do not try it unless asked. To edit, use an ordinary (possibly sparse) working copy.
