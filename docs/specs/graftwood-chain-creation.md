# Graftwood chain creation

- **Status:** Implemented (phase 15)
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#delivery-phases)
- **Related:** [`graftwood-git-ingestion.md`](graftwood-git-ingestion.md),
  [`graftwood-persistence.md`](graftwood-persistence.md#group-commit),
  [`graftwood-api.md`](graftwood-api.md)
- **Plan:** [`../plans/graftwood-chain-creation.md`](../plans/graftwood-chain-creation.md)
- **Phase:** 15 of the [delivery phases](graftwood-architecture.md#delivery-phases)

`CreateChain` creates a run of changesets, each the child of the one before, in one request and one
durable flush. It is an additive protocol change (1.6), and `gw git import` uses it.

## Problem

A durable `gw git import` costs 11 to 12 ms a commit on a laptop where a flush takes about 5 ms
(`benchmarks/GIT.md`): every changeset names the one before it, so the client cannot send them
together without knowing the previous id, which only the server computes, and each
`CreateChangeset` is flushed before it answers (objects, then metadata). Ten thousand commits are
ten thousand round trips and twenty thousand flushes. The roadmap named this lever and left it.

## Goals

- Create a linear run of changesets in one request, sharing one flush.
- Keep every changeset valid on its own: a chain is a convenience, not a new kind of object.

## Non-goals

- **Merges, or a graph in one request.** A chain is linear: each changeset's only parent is the one
  before it. A first changeset may have any parents a single `CreateChangeset` may have.
- **All-or-nothing.** A chain that fails part way leaves the changesets before the failure created
  (valid, unreferenced), as a sequence of single requests would. The error names the failing one.
- **Moving a ref.** Nothing in the chain is referenced; the caller moves the ref afterwards, as with
  `CreateChangeset`.

## Proposed behavior

`POST /v1/changesets/chain` (protocol 1.6):

```json
{ "parents": ["<id>"], "changesets": [
  { "changes": [...], "author": "a", "message": "m", "metadata": {} } ] }
```

Response: `{ "changesets": [ { "id", "lsn", "root_tree" } ] }`, one per request item, in order.

- `parents` are the first changeset's parents, first parent first; empty only for the repository's
  first changeset, as for `CreateChangeset`. Every later changeset has exactly one parent: the
  changeset before it in the chain.
- Each item is validated and created as `CreateChangeset` would, with the same rules.
- A chain has at least one and at most 1,000 items; otherwise `LimitExceeded`.
- A failure at item `i` (counting from 0) stops the chain, returns that item's error with the message
  prefixed `changeset i of the chain: `, and leaves items before `i` created. The error code is the
  item's own.
- The server creates the whole chain in one write group, so its objects and its log records are made
  durable together, once.
- Retrying: like `CreateChangeset`, a chain is repeated only when a tier says it did not process it.

## Invariants

- A chain's result is exactly what the same requests sent one at a time would have made, with
  the same ids given the same clock.
- One flush per chain, not per item.
- The protocol is additive: a 1.5 client works against a 1.6 server.

## Acceptance criteria

- A chain of `n` items creates `n` changesets each parented on the one before, with the ids and log
  positions a sequence of single creations gives.
- A chain with a bad item creates the items before it, returns the error with its position, and
  creates nothing after.
- An empty chain and one of 1,001 items are `LimitExceeded`.
- `gw git import` uses chains and produces the same history as before, byte for byte
  (same ids), and a durable import is faster on a machine where a flush is slow; the numbers are in
  `benchmarks/GIT.md`.
