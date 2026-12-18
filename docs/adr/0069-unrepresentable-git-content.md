# 0069: Git content graftwood cannot represent

Status: Accepted. Roadmap: 10.3.

## Decision

A git repository may contain things the changeset and tree model cannot hold. There are two kinds, and they are handled differently: **entries** can be omitted from a tree, but **commits** cannot be omitted without rewriting the graph.

- **An entry the tree cannot hold fails the import by default**, naming the commit and path. `gw import --skip-unrepresentable` omits that entry instead and records it in the report. The entries are: a path that is not valid UTF-8, a name or path over the model's limits (`MAX_NAME_LEN` 255 bytes, `MAX_PATH_LEN` 4096), a blob over the size limit (`MAX_BLOB_SIZE`, or the server's lower `max_blob_bytes`), and a gitlink (submodule, mode `160000`). The skip mode also suppresses later changes to an omitted path, so a later delete of something never added is not sent to the server.
- **An omission is visible.** The report lists every omitted path and commit, and the verification tool (task 10.12) compares trees, so an import that skipped entries cannot be mistaken for a faithful one.
- **Metadata the changeset cannot hold is converted deterministically, never skipped.** A commit is a graph node; dropping one would rewrite its children. A message or author that is declared non-UTF-8 or is invalid UTF-8 is decoded lossily (invalid bytes become U+FFFD), and an author over 1024 bytes or a message over 1 MiB is truncated at a UTF-8 boundary. Both are reported. The conversion is deterministic, so a re-import produces the same changeset and the SHA mapping (ADR 0068) stays idempotent.
- **Case-colliding paths are imported.** The model is case-sensitive (ADR 0007) and nothing in a tree stops `README` and `readme` existing. The import reports them, because a checkout on a case-insensitive filesystem cannot hold both, but it does not reject them: the repository is still representable.
- **Git LFS pointers are imported as their pointer files.** They are ordinary blobs; resolving the LFS object is out of scope. The report counts them by path, so an operator knows the content is a pointer.
- **Symlinks, executable bits and empty files are imported** with their modes and content. Empty directories do not exist in git, so there is nothing to decide.
- **Tags and branches other than `main` and `release/*` are not entries and not metadata.** Their handling is task 10.9.

## Why

Skipping a file changes the tree, but skipping a commit changes every later commit's parents and IDs, which is far worse and impossible to report as a local omission. Defaulting to failure for entries makes the common case (a clean repository or a small edge case an operator can see and decide about) explicit. Lossy metadata conversion is the only choice that keeps the graph intact; the alternative is refusing the whole repository over one old commit message. Everything converted or omitted is reported, so the migration guide (task 10.23) can tell an operator exactly what changed.

## Consequences

- `gw import` needs `--skip-unrepresentable` and a machine-readable report listing omitted entries and converted metadata.
- The importer tracks omitted paths so it can suppress later deletes and modifications of them.
- Verification (task 10.12) must not expect a skipped path, but must still compare every path that was imported.
- A repository with submodules needs the operator's decision: skip them (losing the gitlink) or fail and use a different migration strategy.

## Open

- Whether submodules can be converted to a recorded file that names the commit, which would preserve the pointer without pretending it is a directory. Left until a real migration needs it.
