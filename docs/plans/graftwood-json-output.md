# Plan: JSON output

- **Status:** Done (phase 13)
- **Specification:** [`../specs/graftwood-json-output.md`](../specs/graftwood-json-output.md)
- **Builds on:** [`graftwood-agent-skill.md`](graftwood-agent-skill.md), whose recoveries an agent
  reads by code, and [`graftwood-restore.md`](graftwood-restore.md).

## Goal

`gw --json` for the seven working-loop commands, a JSON error object, and the skill updated.

## Non-goals

As in the spec: other commands, streaming, protocol changes.

## Design

- `Cli` gets a global `--json`. The existing `print_*` functions take a `json: bool` and branch
  where they write, so a command's work is done once and only its rendering differs; the
  rendering is a `serde_json::json!` value written with one `writeln!`.
- `Error::code()` returns the variant name (the server's own code for `Error::Server`) and
  `Error::paths()` the paths of the four that carry them. The skill's test already lists every
  taught name, so a test checks `code()` against that list.
- `cli::error_json(&Error) -> String` renders the failure object; `main` prints it to standard
  error when `--json` is set.
- Unsupported commands return a new `Error::JsonUnsupported { command }` before doing anything.

## Tasks

Each starts with a failing test and ends with the four contract commands green.

### 1. Error codes and the error object

- Tests first: `code()` for every variant against the names the skill teaches; `paths()` for the
  four; `error_json` for `UpdateConflict` (code, message, paths) and for a server error (its own code).

### 2. The seven commands

- Tests first, one per command: the document parses, has the fields, and a failure of the command
  prints nothing on standard output. A test shows the text output of the same command unchanged.
- `--json` on `import` (unsupported) is `JsonUnsupported` and writes nothing.

### 3. The binary and the skill

- A binary test runs `gw --json status` and a failing `gw --json update` and parses both streams.
- `commands.md` says `--json` and shows the documents; `recovery.md` points to `code`; the skill's
  tests parse the commands it shows and compare the embedded files.

### 4. Docs

- Spec Implemented, plan Done, roadmap, architecture, indexes.

## Amendment: the remaining commands (phase 14)

`version`, `server-info`, `import`, `remote` (print, `set`, `check`), `land`, `rebase`, and `revert`
take `--json` too, as the spec's amendment says; `git` and `skill` stay refused.

- Tests first: one per command that parses its document and pins its fields; `remote` in each of its
  three forms and with no remote set; `revert` both when it lands and when the ref already undoes it.
- `json_unsupported` shrinks to `git` and `skill`; the skill's `commands.md` table gains the rows.
- Mutation checks as for the first round.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --all-targets --all-features
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

## Completion checklist

- [x] 1. Error codes and the error object
- [x] 2. The seven commands
- [x] 3. The binary and the skill
- [x] 4. Docs and indexes

## What changed in the build

The design held, with these notes:

- **The printers branch on `--json` where they write,** as planned, so each command's work is done
  once. `log` and `diff` still stream to the text writer and collect for JSON, since JSON is one
  document.
- **`Error::code()` and `Error::paths()` are public,** and `gw::error_json` renders the failure
  object; `main` prints it when `--json` is set. `Error::JsonUnsupported` is new and taught in the
  skill's table. The error table test now checks the new names.
- **`Mark` became visible to the CLI** (`commands::Mark`) so status can name changes in words.
- **A usage error is still clap's text,** as the spec says, since it happens before `gw` knows what
  to print.

## Mutation checks

| Guard | Mutation | Caught by |
| --- | --- | --- |
| A command without a JSON form refuses it | `import` accepted | `a_command_without_a_json_form_refuses_it_and_does_nothing` |
| `paths` only where an error carries them | never added | `a_failure_prints_a_code_a_message_and_the_conflicting_paths` |
| `status` prints JSON when asked | the branch disabled | `every_working_loop_command_prints_its_document` |
| A failure prints the object on standard error | the branch disabled | `tests/json.rs` |

## What changed in the build: the amendment (phase 14)

- The amendment's commands branch on `--json` where they write, as the first seven do;
  `server-info` and `remote check` share one `print_server_info`, so they cannot differ.
- `json_unsupported` is now `git` and `skill` only; the skill's table and its `JsonUnsupported` row say so.
- `remote`'s working-copy source and `remote set` are tested in `tests/json.rs`, which runs the
  binary in a directory of its own: the unit tests share one process, and a test that changed its
  working directory would race the others.
- The first attempt at the `land`/`rebase`/`revert` test used `history()` on a server that already
  held a root, which the server refuses (a repository has one root); it now uses a server of its own.

### Amendment mutation checks

| Guard | Mutation | Caught by |
| --- | --- | --- |
| `git` and `skill` still refuse `--json` | `skill` accepted | `a_command_without_a_json_form_refuses_it_and_does_nothing` |
| `revert` says when the ref already undoes the change | `moved` always true | `the_remaining_commands_print_their_documents` |
| `remote` names its source | `source` always `default` | `remote_prints_where_gw_would_look_and_set_says_where_it_wrote` |
