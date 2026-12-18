# 0075: Export needs read access to the whole repository

Status: Accepted. Roadmap: 10.19.

## Decision

- **An export is all or nothing.** Before writing anything, `gw export` asks the server whether the caller may read every path (`CanReadAll`, protocol version 5 operation 33). If not, it refuses and writes no git repository.
- **Denied paths do not appear in a partial form.** A partial reader's `History`, `DiffChangesets` and `DiffAgainstMergeBase` answers are filtered by the access layer (ADR 0048), so exporting with such a token would silently omit files and produce a git tree that is not what the changesets describe. That is worse than refusing: the result would look complete.
- **The check is its own operation, not an error on a read.** It is an ordinary question whose answer is a bool, so it needs no new error code and a client can ask before doing work. The access layer answers it with `allows_everywhere(who, repo, read)`; without a policy every path is readable and the answer is true.
- **Export needs only read access; it never moves a graftwood ref.** The branches it writes are in the target git repository on the client's machine, not on the server, so no `admin` permission is involved. Reading the history and blobs is all the server is asked for.

## Why

A git repository is a complete snapshot; omitting files because the caller cannot see them would create a history that cannot be trusted and would not round-trip. Checking first is simple, cheap and honest. Reusing the existing filtered operations would hide the problem, and asking for `admin` would be more than an export needs for a new target.

## Consequences

- A deployment that exports regularly gives its export job a token with read on the whole repository.
- `gw export` needs a version 5 server; `gw import` needs version 4.
- A future partial export can be added deliberately, with the omissions listed in its report, but it must not be the default.

## Open

- Exporting a single readable subtree as a separate history. That is a different operation with its own permissions question.
