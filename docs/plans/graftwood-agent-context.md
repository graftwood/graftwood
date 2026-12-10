# Plan: Agent context

- **Status:** Done (phase 18)
- **Specification:** [`../specs/graftwood-agent-context.md`](../specs/graftwood-agent-context.md)
- **Builds on:** [`graftwood-agent-skill.md`](graftwood-agent-skill.md), which teaches it, and the
  data model's `metadata` map.

## Goal

`gw commit --meta` and the `GRAFTWOOD_AGENT_*` variables record `agent.*` context, `gw show` reads it
back, and the skill teaches both.

## Non-goals

As in the spec: enforcing meaning, trust, recording prompts.

## Design

- `crates/graftwood/src/context/`: `agent_metadata(flags, env) -> Result<BTreeMap<String, String>>`
  (the key family, the length and newline rules, the environment, the flag overriding it), with its
  own tests; `Error::BadMetadata { arg, reason }`.
- `commands::commit` takes the metadata and puts it on the `CreateChangeset`; the server's rebase
  already keeps stored metadata.
- `Command::Show` prints a changeset from `client.changeset`, as text or JSON.
- The skill: `commands.md` (the flag, the variables, `gw show`, the value rule), `recovery.md`
  (`BadMetadata`), and one line in `SKILL.md`.

## Tasks

Each starts with a failing test and ends with the four contract commands green.

### 1. The metadata and the error

- Tests first: the four variables map to the four keys; empty variables are ignored; `--meta`
  overrides the environment for a key; a key outside `agent.`, no `=`, a 257-byte value, and a newline
  are each `BadMetadata`; none and nothing set gives an empty map.

### 2. `gw commit --meta`

- Tests first: a commit carries the flag's and the environment's keys; a refused `--meta` commits
  nothing (the ref and the working copy are untouched); a commit that lands rebased keeps its keys.

### 3. `gw show`

- Tests first: text and JSON for a changeset and for a ref name, with parents and metadata; an unknown
  id is `NotFound`; `--json` is accepted.

### 4. The skill and the records

- Skill files updated and their tests pass; specs Implemented, plan Done, roadmap, indexes.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --all-targets --all-features
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

## Completion checklist

- [x] 1. The metadata and the error
- [x] 2. `gw commit --meta`
- [x] 3. `gw show`
- [x] 4. The skill and the records

## What changed in the build

- **`commit` kept its signature.** Thirty-odd tests call it; a new `commit_with` takes the metadata,
  and `commit` (test-only now) delegates, so no call site changed.
- **The refusal is before the commit,** as the spec says: `agent_metadata` runs first in `print_commit`,
  and a test shows a refused `--meta` leaves the working copy and the ref untouched.
- **The environment is tested twice:** the unit tests pass a closure for the environment (the process
  environment is shared by parallel tests), and `tests/json.rs` runs the binary with real variables.
- **The skill's required version** was stale: it asked for gw 0.2.2 while teaching `restore`, `--json`,
  and now `--meta` and `show`. It asks for 0.2.7, the release that has them all; the skill test caps
  that at the release after the current one, so it was set after v0.2.6 shipped.
- **Server-side policy** (a repository that requires the context) is not built; the spec leaves it open.

## Mutation checks

| Guard | Mutation | Caught by |
| --- | --- | --- |
| Only the `agent.` family through `--meta` | any key accepted | `a_flag_that_is_not_an_agent_key_value_pair_is_refused` |
| A flag overrides the environment | the environment read last | `a_flag_overrides_the_environment_and_adds_other_agent_keys` |
| A value has no newline | the check dropped | `a_value_that_is_long_or_has_a_newline_is_refused_wherever_it_came_from` |
| A refused `--meta` commits nothing | the check moved after the commit | `a_commit_with_no_context_records_none_and_a_refused_meta_commits_nothing` |
| `gw show` prints the metadata | the lines dropped | `a_commit_records_the_agent_context_it_was_given_and_show_reads_it_back` |
