# Plan: Chain creation

- **Status:** In progress (phase 15)
- **Specification:** [`../specs/graftwood-chain-creation.md`](../specs/graftwood-chain-creation.md)
- **Builds on:** [`graftwood-git-ingestion.md`](graftwood-git-ingestion.md), whose import it speeds
  up, and [`graftwood-persistence.md`](graftwood-persistence.md), whose write group it uses.

## Goal

`CreateChain` in the protocol, engine, server, and client, and `gw git import` using it.

## Non-goals

As in the spec: merges, all-or-nothing, moving a ref.

## Design

- `graftwood-proto/src/changeset/`: `CreateChain`, `ChainItem`, `ChainCreated`; protocol 1.6.
- `graftwood-core`: `Repository::create_chain`, which runs the items inside `group`, so one flush;
  `Error::InChain { index, source }` whose `code()` is the source's.
- `graftwood-server`: `POST /v1/changesets/chain` through the combiner's write path.
- `graftwood` client: `create_chain`, written as `create_changeset` is (a retried write only when
  `processed` is false).
- `gw git import`: after the root (which is created and recorded alone, as now), `publish` sends the
  window's planned changesets as chains of at most 100.

## Tasks

Each starts with a failing test and ends with the four contract commands green.

### 1. Protocol 1.6

- Tests first: the serde form of the three types, an old body unaffected, the version tests.

### 2. The engine

- Tests first: a chain equals the same creations one at a time (same ids, same lsns, with a fixed
  clock); a bad item stops it with its index and keeps the earlier ones; an empty chain and 1,001
  items are `LimitExceeded`; one flush for a chain on a counting store, against `n` for singles.

### 3. The route and the client

- Tests first: the route over real HTTP, the error body's code and message, the daemon forwarding
  it, and the client's retry rule.

### 4. `gw git import`

- Tests first: an import produces the same ids as before; a failing item mid-window leaves the
  earlier ones and the ref unmoved; the root is still created and recorded alone.
- Measure the durable import before and after and put the numbers in `benchmarks/GIT.md`.

### 5. Docs

- Spec Implemented, plan Done, roadmap, architecture, API spec, indexes.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --all-targets --all-features
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

## Completion checklist

- [ ] 1. Protocol 1.6
- [ ] 2. The engine
- [ ] 3. The route and the client
- [ ] 4. `gw git import`
- [ ] 5. Docs and indexes
