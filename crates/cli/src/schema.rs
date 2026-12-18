//! A description of what `gw` prints with `--json`, and of its exit codes
//! (task 5.13, ADR 0038).
//!
//! Each command's JSON is described as an object of field names to types. A
//! type is one or more of `string`, `int`, `bool`, `array`, `object`, `null`
//! joined by `|`, and a trailing `?` marks a field that is sometimes absent.
//! Every document also carries `schema` and `command`. The description is
//! printed by `gw schema` so that programs (and the agent skill's tests) can
//! check what they read, and the tests of this crate check every command's
//! real output against it.

use serde_json::{Value, json};

use crate::report::{ErrorKind, SCHEMA_VERSION};

pub fn exit_codes() -> Value {
    json!({
        "0": "success",
        "1": ErrorKind::Failed.name(),
        "2": ErrorKind::Usage.name(),
        "3": "conflicts: the work was done, but conflicts need a decision",
        "4": ErrorKind::Unavailable.name(),
        "5": ErrorKind::Unauthorized.name(),
        "6": ErrorKind::NotFound.name(),
        "7": ErrorKind::WorkingCopy.name(),
        "8": ErrorKind::Unsupported.name(),
    })
}

pub fn commands() -> Value {
    json!({
        "checkout": {
            "directory": "string", "base": "string", "files": "int", "sparse": "array",
            "fetched": "object",
        },
        "status": {
            "base": "string|null", "clean": "bool", "changes": "array", "conflicts": "array",
            "skipped": "array",
        },
        "restore": { "restored": "array" },
        "diff": { "files": "array" },
        "log": { "from": "string", "path": "string|null", "entries": "array" },
        "blame": { "path": "string", "at": "string", "lines": "array" },
        "commit": { "changeset": "string", "files": "array", "landed": "object|null" },
        "update": {
            "from": "string", "to": "string", "updated": "array", "merged": "array",
            "conflicts": "array",
        },
        "resolve": { "path": "string", "remaining": "array" },
        "land": { "changeset": "string", "target": "string", "outcome": "object" },
        "rebase": {
            "result": "string?", "base": "string?", "paths": "array?", "from": "string?", "to": "string?",
            "updated": "array?", "merged": "array?", "conflicts": "array?", "rebased_from": "string?",
        },
        "revert": {
            "result": "string", "changeset": "string?", "undoes": "string?", "paths": "array?",
        },
        "compare": { "base": "string", "head": "string", "merge_base": "string|null", "files": "array" },
        "merge-base": { "a": "string", "b": "string", "bases": "array" },
        "is-ancestor": { "ancestor": "string", "descendant": "string", "is_ancestor": "bool" },
        "search": { "at": "string", "pattern": "string", "files": "array", "more": "bool" },
        "refs": { "refs": "array" },
        "import": {
            "repo": "string", "commits": "int", "changesets": "int", "blobs": "int",
            "omitted": "array", "converted": "array", "case_collisions": "array",
            "lfs": "array", "refs": "array", "unmoved": "array", "rewritten": "array",
            "ignored": "array", "up_to_date": "bool",
        },
        "export": {
            "repo": "string", "commits": "int", "refs": "array",
        },
        "verify-import": {
            "repo": "string", "commits": "int", "trees": "int", "diffs": "int",
            "contents": "int", "blames": "int", "problems": "array",
        },
        "mount": { "revision": "string?", "address": "string?", "port": "int?", "mount": "object?", "stopped": "bool?" },
        "skill": { "action": "string", "version": "string", "path": "string?", "result": "string?", "files": "array?" },
        "sparse": {
            "directories": "array", "added": "int?", "removed": "int?",
        },
    })
}

pub fn describe() -> Value {
    json!({
        "schema_version": SCHEMA_VERSION,
        "common_fields": { "schema": "int", "command": "string" },
        "exit_codes": exit_codes(),
        "error": {
            "schema": "int",
            "error": "object",
            "error_fields": {
                "kind": "string", "exit_code": "int", "message": "string", "next": "string|null",
            },
        },
        "commands": commands(),
    })
}
