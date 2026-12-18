# Migrating a git repository

How to move a git repository to graftwood, verify the result, cut over, and go back if you need to. The import and export decisions are ADRs 0067 to 0077. There is **no live two-way mirror**: import and export are explicit batch operations (ADR 0077).

## Before you start

- The server must speak protocol version 4 for `gw import` and version 5 for `gw export` (`gw export` asks `CanReadAll` first).
- `git` must be installed **on the machine running `gw`**, not on the server. Translation happens in the client (ADR 0072, 0076).
- Import recording the commit mapping needs **read and write on every path**, and moving refs needs `admin`. Running the import without `admin` still creates the history and lists the refs it could not move under `unmoved`; run it again with permission to move them. Recording mappings requires whole-repository write because the mapping is metadata on the server (`RecordGitCommits`).
- Export needs read access to **every** path; a partial reader's history is filtered, so `gw export` refuses rather than writing an incomplete repository (ADR 0075). It needs no `admin`, because the branches it writes are in the local target git repository.
- Import into an empty repository. If `main` already exists with history that did not come from this git repository, the import stops instead of mixing the two.

## Import

```sh
gw import /path/to/git-repo --repo project
gw verify-import /path/to/git-repo --repo project
```

`gw import --remote https://example.com/repo.git` fetches the remote into a temporary mirror first, so the importing machine need not have a checkout. `--max-blob-bytes N` sets the blob limit the importer enforces; pass the server's `limits.max_blob_bytes` when it is configured below the default (`268435456`), so an oversized blob is omitted and reported under `--skip-unrepresentable` instead of failing late. An empty or unreadable author becomes `unknown`, metadata conversions are listed under `converted`, paths that differ only in case under `case_collisions`, and git LFS pointer files under `lfs`.

By default only `main` and `release/*` branches become refs (ADR 0071). Other branches and all tags are listed and ignored. Add `--all-refs` to import the history reachable from every branch and from every tag that points at a commit, as unlanded changesets; only `main` and `release/*` still become refs.

Entries the model cannot hold — including blobs over the limit (`--max-blob-bytes`) — stop the import, naming the commit and path. Add `--skip-unrepresentable` to omit them and have the report list every omission. The report is the migration record: commits imported, changesets created, blobs uploaded, refs moved or unmoved, rewritten refs, ignored refs, omitted paths, converted metadata, case-colliding paths and LFS pointers.

Re-running the same command is incremental: it reads only what follows the last imported tip, using the mapping stored on the server (ADR 0068). A branch imported only with `--all-refs` has no ref to remember its tip, so an unmoved tip is recognised by its mapping and skipped; a branch that moved is walked again (creation is idempotent). A git force-push is reported and the graftwood ref is **not** moved; the new commits are still imported as unlanded changesets. Decide deliberately whether to move the ref or discard the rewrite.

`gw verify-import` compares the result with git: parent order, the first-parent diff at every commit, the whole tree (paths and modes) every Nth commit, content for sampled files, and blame for sampled files at each tip. Use `--every N` on a large history and `--content`/`--blame` to choose how much is sampled. It exits 1 and lists the differences if anything does not match.

## Cutting over

1. Run the import and `verify-import`.
2. Stop pushes to the git repository (make it read-only, or tell the team).
3. Run the import once more; it is incremental and reports nothing new.
4. Point CI and agents at the server. CI commands such as `log`, `compare`, `blame` and `search` need no checkout (`docs/ci.md`); developers run `gw checkout main`.
5. Keep the git repository as the rollback path.

Do not run `gc` with a retention shorter than a long import: refs move only after all commits are written, so the freshly imported changesets are unlanded until then (ADR 0055). Pause `gc` or leave the default retention in place during the cut-over.

## Export (going back, or publishing to git)

```sh
gw export /path/to/target --init
gw export /path/to/target            # incremental
gw export /path/to/target --ref release/1
```

Every graftwood ref becomes a git branch of the same name; tags are not created (ADR 0074). Export is incremental: it reads the target branch's tip, maps it back to a changeset, and writes only what follows. A target branch that did not come from this history is refused rather than overwritten. Fast-import updates refs without touching the target worktree, so run `git reset --hard` (or switch branches) there before reading the exported files. Branch names follow git's ref rules; a ref whose name is not a valid git branch is refused.

Export is deterministic: the same changesets onto the same base produce the same git object IDs. It does **not** reproduce the original git commit IDs of imported history, because the committer, the author's timezone and any signature were never stored (ADR 0073, 0076). `gw export` writes the changeset's author as the committer and uses UTC.

## What is kept and what is lost

| Data | git to graftwood | graftwood to git |
|---|---|---|
| Trees, file content, executable bit, symlink | Kept | Kept |
| Parents and their order, merge topology | Kept | Kept |
| Author (`Name <email>`) | Kept (lossy if not UTF-8) | Kept |
| Author time | Kept as seconds since the epoch; timezone dropped | Kept; timezone is UTC |
| Commit message | Kept (lossy if not UTF-8; truncated over 1 MiB) | Kept |
| Committer and committer time | **Lost** | Set to the author |
| Signatures, encoding headers, notes, grafts, replace refs | **Lost** | **Lost** (not created) |
| Diffs against non-first parents | **Lost** (the first-parent diff is stored) | The first-parent diff is written |
| Git object IDs | **Lost** (new changeset IDs) | **Lost** (new commit IDs) |
| Tags | Not refs; reported and ignored (their commits are imported only with `--all-refs`) | **Not created** |
| Branches other than `main` and `release/*` | Reported and ignored unless `--all-refs`, then unlanded | Refs only, so they are not written |
| Submodules (gitlinks) | Stop the import, or omitted with `--skip-unrepresentable` | Not written (never imported) |
| Non-UTF-8 paths and names over the limits | Stop the import, or omitted with `--skip-unrepresentable` | Not written |
| Files over `MAX_BLOB_SIZE` (or the server's limit) | Stop the import, or omitted with `--skip-unrepresentable` | Not written |
| Case-colliding paths | Imported; reported because a case-insensitive checkout cannot hold both | Written as-is |
| Git LFS pointers | Imported as the pointer file; the LFS object is not fetched | Written as the pointer file |
| Empty commits | Kept as empty changesets | Kept as empty commits |
| Octopus merges | Every parent kept in order | Every parent written with `merge` |

A lossy conversion is deterministic, so a re-import produces the same changesets. It is reported when it happens.

## If you need to roll back

The source git repository has not been modified by the import. Before the cut-over, it is the complete original. After exporting, the target git repository has the same trees and first-parent history; you can keep using it even though its commit IDs differ from the source. The graftwood server keeps the mapping between imported and exported commits, so either side can be imported into a new server again.

## A live mirror is not supported

There is no continuous two-way sync (ADR 0077). If you need both systems for a while, run import and export on a schedule and treat it as a batch bridge: each run is idempotent, a force-push is reported rather than followed, and conflicts are resolved in graftwood or git by people, not automatically.
