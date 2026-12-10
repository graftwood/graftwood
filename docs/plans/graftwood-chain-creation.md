# Plan: Chain creation

- **Status:** Done (phase 15)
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

- [x] 1. Protocol 1.6
- [x] 2. The engine
- [x] 3. The route and the client
- [x] 4. `gw git import`
- [x] 5. Docs and indexes

## What changed in the build

- **`Repository::group` became re-entrant.** The server already wraps every write in a group (the
  combiner), so a `create_chain` that grouped itself began a second transaction inside the first,
  and the durable SQLite store refused it ("cannot start a transaction within a transaction"). The
  in-memory tests could not have found this; the durable benchmark scenario did. A group started
  inside an open one now joins it, and a panic resets the flag so a later group is a real one.
  `create_chain` therefore groups its own items for a caller using the engine directly, and joins
  the server's group when the server calls it.
- **`gw git import`'s window is unchanged;** within a window the root is still created and
  recorded alone, and the rest are sent as chains of at most 100 (`CHAIN`).
- **A failed item is `Error::InChain`,** whose code is the item's own, so a client branching on
  `InvalidChange` still sees it.
- **Measured** on the Apple silicon laptop (release build, durable, 4 KiB files, 10 directories),
  against the numbers before this change on the same machine the same day:

  | | before | after |
  | --- | ---: | ---: |
  | 1,000 commits, durable | 11,179 ms | 422 ms |
  | 10,000 commits, durable | 117,615 ms (measured 2026-12-05) | 8,141 ms |
  | 1,000 commits, in memory | 260 ms | 233 ms |

  That is about 26 times faster at 1,000 commits and 14 at 10,000 where a flush is slow, and about
  10% in memory, where there was no flush to share. The 10,000-commit "before" is from
  `benchmarks/GIT.md`, not remeasured today.

## Mutation checks

| Guard | Mutation | Caught by |
| --- | --- | --- |
| Each changeset is the child of the one before | the next parent not updated | `a_chain_makes_what_the_same_requests_one_at_a_time_would_have` |
| A failing item is named by position | the index shifted | `a_bad_item_stops_the_chain_keeps_the_ones_before_it_and_names_its_position` |
| An empty chain is refused | the check dropped | `an_empty_chain_and_one_past_the_limit_are_refused` |
| A group inside a group joins it | the join removed | `a_group_inside_a_group_joins_it_and_a_panic_does_not_leave_it_open` |
| A panic does not leave a group open | the reset removed | the same test |
| The import chains from the last changeset | the parent dropped | `a_history_longer_than_a_chain_is_imported_in_several_requests_and_equals_gits` |
