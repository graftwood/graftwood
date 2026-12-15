# `--json` output and exit codes

With `--json`, stdout is exactly one JSON document, for success and failure. Without it you get text for people. Every document has `schema` (the format version, 1) and `command`. New fields may appear at any time, so ignore fields you do not know. `gw schema` prints every command's fields and types and the exit-code table.

## Failures

```json
{"schema": 1, "error": {"kind": "not_found", "exit_code": 6, "message": "...", "next": "..."}}
```

`kind` is one of `failed`, `usage`, `unavailable`, `unauthorized`, `not_found`, `working_copy`, `unsupported`. The process exit code equals `exit_code`.

## The commands you will parse most

`gw --json status`

```
base: string|null   clean: bool
changes: [{path, status: "modified"|"added"|"deleted"}]
conflicts: [{path, kind}]
```

`gw --json commit ...`

```
changeset: string (the new changeset's ID)
files: [path]
landed: null | {result: "landed"|"already_landed"|"conflicts"|"contended", ...}
```

When `landed.result` is `conflicts` the exit code is 3 and `landed.paths` lists them.

`gw --json update`

```
from, to: string   updated: [path]   merged: [path]   conflicts: [{path, kind}]
```

`gw --json log` has `entries: [{id, author, message, timestamp, date, parents}]`.
`gw --json blame PATH` has `lines: [{line, origin, origin_line, author, text}]`.
`gw --json diff` has `files: [{path, status, diff}]` where `diff` is a unified diff.
`gw --json refs` has `refs: [{name, id}]`.
