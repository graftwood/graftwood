# Plan: JSON output

- **Status:** In progress (phase 13)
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

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --all-targets --all-features
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

## Completion checklist

- [ ] 1. Error codes and the error object
- [ ] 2. The seven commands
- [ ] 3. The binary and the skill
- [ ] 4. Docs and indexes
