# 0070: Read git with git's own plumbing

Status: Accepted. Roadmap: 10.4.

## Decision

`gw import` reads a git repository by running the real `git` binary, with plumbing commands, and does not link a git library.

- **Validate once:** `git rev-parse --git-dir` (and `--show-object-format`) establishes that the path is a repository and whether it is SHA-1 or SHA-256. A missing or failing `git` fails the command with a clear message, not a panic.
- **Order:** `git rev-list --topo-order --reverse --parents <tips> --not <mapped tips>` lists commits parents-first, and carries each commit's parents, so the importer can stream it instead of loading the history.
- **Content:** one long-lived `git cat-file --batch` process serves commit objects (author, message, tree, parent lines) and blob contents. A separate `--batch-check` asks for sizes before a blob is read, so the size limit (ADR 0069) is enforced without reading a huge object.
- **Changes:** `git diff-tree -r -z --no-renames --no-commit-id <first-parent> <commit>` gives the first-parent change list with modes; a root commit uses `--root`. `--no-renames` is deliberate: the model is path-based and copy and rename detection is derived data, so a rename becomes a delete and an add at the right paths.
- **Bounded memory:** the commit list is consumed as a stream, and one commit's diff and blobs are held at a time. Memory follows the largest single file and diff, not the repository.
- **No `git fast-export` for reading.** It emits a stream that still has to be parsed, gives less control over which objects are read, and handles fewer edge cases (submodules, unusual modes) than the plumbing above.

## Why

The correctness and speed of reading packed objects, deltas, alternates, shallow and SHA-256 repositories is exactly what git already implements; a Rust library would add a large dependency and audit surface to reimplement it, and would still need periodic updates to follow git's format. The repository already shells out to git in the benchmark harness. Argument vectors are passed directly, never through a shell, and output is parsed from NUL-delimited or `--batch` records, so repository content cannot inject commands.

## Consequences

- The importing machine needs `git` installed; a server-side import (task 10.13) would need it on the server too, which is a reason to keep translation on the client.
- The importer parses git's output formats, so tests cover each format with real git rather than hand-written strings.
- The export direction is decided separately (task 10.14); it will likely use `git fast-import`, which shares this "use git" choice.
- A future Rust reader can implement the same small reader interface without changing the import pipeline.

## Open

- The minimum git version. The plumbing used has been stable for many years; the command will check that each subcommand exists and say what is missing.
