# Plan: Agent context

- **Status:** In progress (phase 18)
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

- [ ] 1. The metadata and the error
- [ ] 2. `gw commit --meta`
- [ ] 3. `gw show`
- [ ] 4. The skill and the records
