# Graftwood scale hardening

- **Status:** Implemented (phase 11)
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#design-principles)
- **Related:** [`graftwood-api.md`](graftwood-api.md),
  [`graftwood-network-tiers.md`](graftwood-network-tiers.md),
  [`../research/openai-pando.md`](../research/openai-pando.md)
- **Phase:** 11 of the [delivery
  phases](graftwood-architecture.md#delivery-phases)

OpenAI's account of scaling its Git monorepo reaches the same core design as
Graftwood by another road, and names a few places where a system like this one
breaks under load. This spec takes the ones that apply and leaves the rest.
It adds one bounded query, states one consistency rule the API leaves implicit,
and adds two ways to find out whether the design holds: a deterministic
simulation of concurrent writers and a measurement of how large a change is on
the wire.

## Problem

1. **`ListRefs` has no bound.** The API lists refs by `prefix` and returns all of
   them. Refs are few by design, but nothing enforces that, and a client that
   lists `refs/` on a server that has grown a million of them asks the server to
   build one response of that size. Pando's own figure for the same mistake is a
   ref advertisement over 100 MiB. `ListTree` is already paginated for this
   reason, and `ListRefs` is not.
2. **The API does not say what two reads of two refs mean.** Each ref moves by its
   own compare-and-swap, so a client that resolves `main` and then `release/1`
   may see `main` at version 9 and a `release/1` that was updated after `main`
   was read. Nothing states that this is allowed, so a client may assume a
   snapshot the server never promised.
3. **The concurrency claims are tested by example, not by exploration.** The
   spec says writers conflict only on the same ref, that `Land` retries to a
   single landing, and that a ref never points at a changeset whose objects are
   missing. The tests prove each for a few interleavings someone thought of. The
   interleavings that break such claims are the ones nobody thought of.
4. **The cost of a write is claimed, not measured.** The first goal is that a
   write's cost is proportional to the size of the change. `graftwood-bench`
   reports medians of wall-clock time, which hides the spread and says nothing
   about bytes, so a change that is cheap on average and ruinous at the 99th
   percentile reads as fine.

## Goals

- Bound `ListRefs` the way `ListTree` is bounded.
- State in the API that refs are versioned independently and that no operation
  returns a consistent view of more than one.
- Check the ref and landing invariants over many seeded, reproducible
  interleavings of concurrent writers, with injected failures.
- Report the distribution of bytes a commit sends, for Graftwood and for git, in
  the benchmark harness.

## Non-goals

- **Compaction of changesets or deltas.** See [Considered and not
  adopted](#considered-and-not-adopted).
- **A multi-ref snapshot.** The refs that matter are few, and a consistent read of
  two of them is the job of a caller that needs one, by resolving, then
  re-resolving, or by naming a changeset instead of a ref.
- **Redirecting bulk reads to an object store, and spreading objects over several
  caches.** Both wait for the things they serve, listed under [open
  questions](#open-questions).
- **Formal models.** A TLA+ or Lean model of the ref protocol is worth doing and
  is a separate piece of work.

## Proposed behavior

### Paginated `ListRefs`

`ListRefs` gains `limit?` and `after?` and its response gains `next?`.

| Operation | Request | Response |
| --- | --- | --- |
| `ListRefs` | `prefix?`, `limit?`, `after?` | `refs: [{ name, target, version }]`, `next?` |

- Refs are returned in name order. `after` is the last name of the previous page,
  and `next` is the name to pass as `after` for the following one. It is absent
  on the last page.
- The server has a maximum page size, whatever the request asks for. A `limit`
  above it is lowered to it, and a missing `limit` means the maximum. The
  maximum is a server setting with a default of 1000.
- A page is a view of the names at the moment it was read. A ref created between
  two pages may or may not appear in the later one, and a name is never listed
  twice.
- `prefix` matches whole path segments, as a `Diff` path prefix does: `release`
  lists `release/1` and not `releases`. The API spec left this unsaid, and this
  spec settles it before the first implementation.
- An `after` outside the prefix is `InvalidArgument`.
- A request with neither field behaves as it did for any server whose refs fit
  in one page, so existing callers that list a few refs are unchanged. A caller
  that needs all of them follows `next`.

The change is additive and raises the protocol's minor version. A client that
ignores `next` sees the first page only, which is the one way an old caller
behaves differently, and only on a server with more refs than a page.

### Refs are independent

The API gains a short section stating:

- Every ref has its own version, and `UpdateRef` is serialized per ref.
- No operation reads two refs atomically. `ResolveRef` twice, or `ListRefs`
  across pages, may observe different moments.
- A caller that needs two refs to agree names a changeset, not a ref. A
  changeset is immutable, so every question about it has one answer.

This is a statement of what is already true, with no code change.

### Deterministic simulation

A harness in `graftwood-core` runs several simulated writers against the
engine's in-memory stores under a seeded scheduler and checks invariants after
every step. The same seed reproduces the same run, byte for byte, with no
threads, wall-clock time, or network.

- **Writers** create changesets, update refs with `expected`, land, rebase, and
  revert, each as a sequence of the engine's own calls. The scheduler picks which
  writer takes the next step from the seed.
- **Faults** are the existing `FaultMode` points: before and after each durable
  write, and a dropped response. A writer that sees a failure does what a client
  does, and asks before it retries.
- **A failing seed is the report.** The harness prints it, and a test that runs
  that seed alone reproduces the failure.

The invariants checked after every step:

1. A ref's version rises by exactly one per successful update, and a rejected
   update changes nothing.
2. Of any set of writers that raced `UpdateRef` on one ref with the same
   `expected`, exactly one succeeded.
3. Every ref's target exists, and so do the changeset's parents, its trees, and
   their blobs.
4. A `Land` whose answer was dropped and that was then retried after asking
   landed once.
5. Two writers on different refs never fail because of each other.
6. Log sequence numbers are gapless and rise by one.

### Measuring what a write costs

`graftwood-bench` gains a scenario and a report column.

- **`CommitSize`** makes a fixed number of commits of varying size to one
  synthetic repository and records, for each, the request bytes `gw` sent
  to commit it, and for git, the size of the pack `git push` would send.
- The report shows the median, the 90th and the 99th percentile for each backend,
  next to the existing timings, and the chart is unchanged. The scenario is
  deterministic: the same fixture and seed give the same sizes.

The point is to show whether the cost of a write follows the size of the change.
If the numbers say it does not, that is a finding about the design, and this
spec's job is only to make it visible.

## Considered and not adopted

- **Compaction of covers.** Pando merges its small packs into geometrically larger
  ones so a client far behind trunk does not fetch tens of thousands of packs.
  A Graftwood client far behind fetches the trees that differ between two root
  trees, and unchanged subtrees are skipped by id, so the work follows the size of
  the difference and not the number of commits between. History queries use
  first-parent skip lists, which are the same idea built into the data model.
- **Advertising one trunk ref.** Pando does this to keep a ref listing small. Our
  refs are `main` and release lines, and work in progress is a changeset, so
  there is no advertisement. Bounding `ListRefs` covers the case where there is.
- **A shared manifest or a replicated commit.** Both were rejected by Pando for
  contention on one key. We have no such key: the log append is a single
  sequence and a ref move is a compare-and-swap on one record.
- **Server-side pack validation in a streaming pass.** Graftwood has no packs.
  Objects are verified by hash on the way in, which is the same property.

## Invariants and constraints

- **Additive protocol.** `ListRefs` with no new field is valid, and a server
  answers it with a first page.
- **No unbounded response.** No route's response size is a function of how many
  refs the server holds.
- **A seed reproduces.** The simulation uses no real time, threads, or network,
  and a failing seed fails the same way on every machine.
- **The simulation uses the public engine.** It does not reach into a store to
  change state a writer could not change.

## Acceptance criteria

- `ListRefs` on a server holding more refs than a page returns the first page
  and a `next`, following `next` returns every ref once in name order, and a
  `limit` above the server's maximum returns the maximum.
- `ListRefs` with an `after` outside the prefix answers `InvalidArgument`.
- A client built before the change still lists a server with a few refs, and
  the serde form of the new fields is pinned by a test.
- The API spec states that refs are independent and names the changeset as the
  way to get one answer.
- The simulation runs a fixed set of seeds in the four contract commands, in a
  time budget stated in the plan, and an invariant violated on purpose, in a
  test-only store, is caught and reported with its seed.
- `graftwood-bench` reports `CommitSize` percentiles for Graftwood and git on
  the existing fixtures, and the scenario's own test shows the same numbers on
  two runs.

## Open questions

- **Redirecting bulk reads.** Pando sends clients URIs so bytes come from the
  blob store and the server stays small. For Graftwood this means `GetObjects`
  answering with a presigned URL for an S3 `ObjectStore`. It only pays once that
  store exists and the cost of the server carrying object bytes is measured. The
  verify-at-every-hop invariant still holds: the client checks the hash of what
  it downloaded.
- **Several caches.** With more than one regional cache per region, routing an
  object id to a cache by consistent hash keeps each cache's memory distinct
  instead of duplicated. The network tiers spec addresses a cache by `--cache`
  configuration, so the daemon would take a list. Wait for a deployment with a
  second cache.
- **Caching immutable metadata.** Pando caches its metadata store as well as its
  blob store. The network tiers spec keeps the log, refs, and derived data away
  from the cache, which is right for refs and the log's tail. A changeset and its
  derived data are immutable by id, so `GetChangesets` could be cacheable like an
  object. That would let a regional cache absorb history reads. It changes a
  stated invariant of the network tiers spec ("mutable data is never cached"),
  which is untouched because these records are not mutable, but "no derived data
  in a cache" would need to be reworded. Measure the server's share of history
  reads before deciding.
- **Push-to-visible latency.** The article's simulation measures the time from a
  push until an independent reader verifies it. Our refs and log are never cached,
  so a landed change is visible at once by design, and the question is only
  whether it stays so under a clone burst. The existing network tiers criterion
  ("a burst of concurrent clones does not delay a `Land` past a bound") covers the
  write side. Whether to add a read-after-land measurement to `graftwood-bench`
  is open.
- **How large the simulation should be.** The number of seeds and writers in the
  contract run is a trade between time and coverage. A longer run belongs in a
  scheduled job, and the plan picks the first numbers.
