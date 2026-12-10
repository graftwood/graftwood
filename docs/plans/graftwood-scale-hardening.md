# Plan: Scale hardening

- **Status:** Done (phase 11)
- **Specification:**
  [`../specs/graftwood-scale-hardening.md`](../specs/graftwood-scale-hardening.md)
- **Builds on:** [`graftwood-rebase-landing.md`](graftwood-rebase-landing.md),
  [`graftwood-network-tiers.md`](graftwood-network-tiers.md)

## Goal

Bound `ListRefs`, state that refs are independent, check the ref and landing
invariants over seeded concurrent runs, and measure the bytes a commit sends.

## Non-goals

As in the spec: compaction, a multi-ref snapshot, redirecting bulk reads,
spreading objects over several caches, and a formal model.

## What task 1 found

Read before the tasks below were changed. Everything that follows was written against it.

- **No `ListRefs` exists** in the engine, the server, the client, or the daemon: only the API spec's
  row. There is nothing to bound, so this phase builds it (decision 1).
- **The engine already holds every ref in memory, in name order.** `Repository` keeps
  `refs: BTreeMap<String, RefValue>` (`repo/mod.rs`), rebuilt by `MetadataStore::replay` when it
  opens, and `get_ref` reads it. So `list_refs` is a range over that map, and **neither
  `MetadataStore` nor SQLite needs a new method or an index**: the SQLite `replay` already
  reads refs `ORDER BY name`. Task 3 therefore changes only the engine, and its store test is
  that a reopened durable repository lists the refs it had.
- **`InvalidArgument` is a server code but not an engine error.** The server answers it for a bad
  id (`ApiError::BadId`), and any unlisted engine code answers 400. Task 3 adds
  `Error::InvalidArgument { reason }` to the engine, with its own test, so `after` outside the
  prefix has an error the engine can return.
- **`LimitExceeded` is what `ListTree` does for a `limit` above its maximum;** this spec says a
  `limit` above the maximum is lowered, which is gentler and is what `ListRefs` does. The
  difference is stated in the API spec's paging section (task 5).
- **Holding every ref in memory bounds nothing about how many there are:** this phase bounds the
  response, as the spec says, not the engine's memory. The spec's non-goal list already leaves
  paging the refs from the store for later.

## Decisions to confirm in review

1. **`ListRefs` is implemented here, not only bounded.** The spec lists it but no
   route, engine method, or client call exists today, so there is nothing to
   bound. Task 1 reads the code first and records what it finds.
2. **Protocol 1.5, additive.** Three optional fields. The version bump is its own
   commit so a client's bind rule is tested before anything uses the fields.
3. **The simulation lives in `graftwood-core`** and uses the engine's in-memory
   stores and `FixedClock`. A server or HTTP layer would add nothing the engine
   does not already decide, and would add threads.
4. **The scheduler is ours, about eighty lines, with a small seeded generator**
   written for it. No `rand` dependency: the generator must not change between
   releases, or old seeds stop reproducing.
5. **`CommitSize` measures request bytes at the client**, not server logs, so the
   scenario needs no server hook. The git side asks `git pack-objects --stdout`
   for the pack a push of that commit would send, against the previous commit.

## Design

**Where the code goes.**

- `graftwood-proto/src/refs/`: the three fields.
- `graftwood-core`: a paginated `list_refs` on the engine, over a new
  `MetadataStore` method if the existing ones cannot answer in name order.
- `graftwood-server/src/api/` and `config/`: the route and `--max-ref-page`.
- `graftwood/src/client/`: a method that follows `next`.
- `graftwood-core/src/testing/simulation/`: the harness, with `mod.rs`,
  `types.rs`, `test.rs`, and `README.md` for its design.
- `graftwood-core/tests/simulation.rs`: the fixed seeds, against the public API.
- `benchmarks/src/scenario/`: `CommitSize`, and `report/` for the percentiles.

## Tasks

Each task starts with a failing test and ends with the four contract commands
green.

### 1. Read the ref code

No change. Find where refs are stored and read (`MetadataStore`, the engine's
`resolve_ref`, the server's `get_ref`), whether the stores can list in name
order, and what the SQLite store would need (an index on name or a range
query). Record the finding at the top of this plan, and change tasks 2 to 4 if
it differs from what they assume.

### 2. Protocol 1.5

- Test first: `crates/graftwood-proto/src/refs/test.rs` pins the serde form of
  the request with and without `limit` and `after`, and of the response with and
  without `next`, and that an old-form body still decodes.
- Add the fields in `refs/types.rs`. Bump `PROTOCOL_VERSION` to `(1, 5)` and
  extend `version/test.rs`. The bind rule is the existing one (a client binds a
  server whose minor is at least its own), so a 1.5 client no longer binds a 1.4 server at
  all; the plan had assumed a per-operation rule that the protocol does not have, and
  adding one is out of scope. A 1.4 client still binds a 1.5 server.
- Update the protocol version in `docs/specs/graftwood-api.md`.

### 3. The engine's `list_refs`

- Tests first, in `crates/graftwood-core/src/repo/test.rs`: refs come back in
  name order; `prefix` matches whole segments (`release` lists `release/1`, not
  `releases`); a `limit` pages and `next` resumes after the last name; a name is
  never repeated when a ref is created between pages; an `after` outside the
  prefix is `InvalidArgument`; a `limit` above the maximum is lowered.
- Implement it over the repository's ref map (`BTreeMap`), which is in name order. A
  test in `graftwood-store` shows a reopened SQLite-backed repository lists the refs it had,
  in order. No store method is added (see "What task 1 found").
- Add `Error::InvalidArgument { reason }` with its own test, and map it in `code()`.

### 4. The route and the client

- Tests first: `crates/graftwood-server/tests/` lists refs through HTTP across
  pages, and refuses a bad `after`; `--max-ref-page` lowers the page; the daemon
  forwards the route unchanged, with the daemon's existing proxy test showing
  that it is never cached.
- Add `GET /v1/refs?prefix&limit&after` in `api/mod.rs`. It does not collide with
  `/v1/refs/{*name}`; a test names both.
- Add the client method in `graftwood/src/client/mod.rs`, with a variant that
  follows `next` to the end for callers that want every ref.

### 5. State that refs are independent

- Edit `docs/specs/graftwood-api.md`: the new `ListRefs` row, the paging rules,
  and the section from the spec. Move the hosting spec's use of `ListRefs`
  (`graftwood-hosting.md`, resynchronizing) to say it follows `next`.
- Add a doc test to the engine's `get_ref` (the engine's name for `ResolveRef`) showing that a caller that needs
  agreement names a changeset.

### 6. The simulation harness

- Tests first, `simulation/test.rs`: the generator gives the same sequence for
  a seed and different sequences for different seeds, and its first outputs for
  one seed are pinned; a schedule of writers is the same on two runs; a store
  that is made to move a ref without raising its version is caught by invariant 1
  with the seed in the message.
- Implement the generator, the scheduler, and the writers' step functions in
  `simulation/`. Writers use only the public engine. Faults use the existing
  `FaultMode` points from `testing/faults.rs`.
- Implement the six invariants as one `check` function that runs after every
  step and returns a typed violation, not a string.
- Write `simulation/README.md`: the design, the public surface, how to rerun a
  failing seed, and why the generator is our own.

### 7. The seeded runs

- `crates/graftwood-core/tests/simulation.rs` runs a fixed list of seeds, three
  writers on one ref, three on different refs, and one with injected faults, each
  for a bounded number of steps. The first numbers are 64 seeds of 200 steps
  and the run must finish in under ten seconds on the CI runner; if it does not,
  reduce the seeds and say so here.
- Add `GRAFTWOOD_SIM_SEEDS` as an environment variable for a longer run, read
  only by this test, documented in `.env.example`. No network or clock is used
  and the default run needs no variable.
- Run the longer count once by hand before opening the pull request, and report
  the result in it.

What task 7 measured: the contract run is 64 seeds of 200 steps for each of the two
scenarios and a quarter of that (16 seeds) for each of the eight fault points, 1.3 s on the
build machine in the debug profile, well under ten seconds. The longer run,
`GRAFTWOOD_SIM_SEEDS=2000` in the release profile, passed in 3.4 s with no violation. The
integration test is behind `required-features = ["testing"]`, so it needs `--features testing`.

### 8. `CommitSize`

- Tests first, `benchmarks/src/scenario/test.rs`: the scenario's sizes are the
  same on two runs of one fixture; a one-line change reports fewer bytes than a
  change to a hundred files; percentiles of a known list are computed as the
  spec says, with the lower middle value for the median as the chart does.
- Implement the scenario in `benchmarks/src/scenario/` and the recording of
  request bytes in the Graftwood backend; the git backend runs `git
  pack-objects --stdout` on the commit's objects and counts the bytes.
- Add median, 90th and 99th percentile to the `report/` table and the JSON. The
  chart is unchanged, and `chart/` ignores the new rows, with a test.
- Update `benchmarks/README.md` and `GIT.md` with what the numbers mean and
  what they do not: the git number is a pack to one remote with the previous
  commit as base, not a measure of every git workflow.

What task 8 changed from the plan: `CommitSize` is a `size` module with its own result type
(`SizeMeasurement`, bytes), **not a `Scenario` variant**, because every `Scenario` is a timed
run that returns a `Duration`, and a byte count forced into one would be a lie. The report gains
a `sizes` field, a second table, and a `commit_sizes` key in the JSON; the chart reads only
`files` and `measurements`, and a test shows it ignores the new key. Graftwood's bytes are
counted by a forwarder between `gw` and the server, not by a hook. Two things the work found:
the working copy's remote (not `--server`) decides where `gw commit` goes, so the scenario
imports through the forwarder; and git's pack sizes varied by a few bytes between runs until
its commit times were fixed. The measurement found that Graftwood sends about 1.25 times git's
bytes on the largest commits, since nothing is compressed (see `benchmarks/README.md`).

### 9. Docs

- Add the phase to the delivery list in
  `docs/specs/graftwood-architecture.md` (this change moves "Later" to 12).
- Add the spec and plan to both `README.md` indexes, and the research note to
  `docs/research/README.md` (done with the spec).
- Mark the spec Implemented and this plan complete when the tasks land.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --all-targets --all-features
cargo test --all-features
cargo test -p graftwood-core --features testing --test simulation
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

## Completion checklist

- [x] 1. Ref code read and findings recorded
- [x] 2. Protocol 1.5
- [x] 3. Engine `list_refs`, both stores
- [x] 4. Route, `--max-ref-page`, client
- [x] 5. API spec states independent refs
- [x] 6. Simulation harness and its README
- [x] 7. Seeded runs, longer run reported
- [x] 8. `CommitSize` and the report columns
- [x] 9. Docs and indexes

## Mutation checks

Each guard was broken in turn and the named tests run; every one failed a test.

| Guard | Mutation | Caught by |
| --- | --- | --- |
| `ListRefs` lists whole segments | the children range started at `prefix`, not `prefix/` | `a_prefix_matches_whole_segments_only` |
| `ListRefs` cursor outside the prefix | the check never fires | `a_cursor_outside_the_prefix_and_a_zero_limit_are_invalid_arguments` |
| The server's maximum page | a `limit` above it no longer lowered | `a_limit_above_the_maximum_is_lowered_and_a_missing_one_means_the_maximum` |
| Simulation invariant 1 | the version check removed | `a_store_that_moves_a_ref_without_raising_its_version_is_caught_with_its_seed` |
| Simulation invariant 5 | the lone-writer check removed | `the_model_refuses_two_winners_of_one_expected_and_a_version_that_skips` |

The first attempt at the whole-segment mutation changed the predicate that only validates the
cursor, so it was caught by a different test than the one named; the table is for the mutation
that breaks the listing itself.

## After the merge

The stack and the agent-skill update merged, and phase 11 shipped in v0.2.4: all sixteen files were
attached, `SHA256SUMS` matches the downloaded tarball and `.deb`, `gh attestation verify` passes on the
macOS tarball, and `gw --version` reports 0.2.4. Four fixes were needed to get CI green that are
not in the tasks above: the server and cache binary tests now wait for a real health answer before
signalling the process, and the server gained a graceful-shutdown test over a Unix socket, because
a process cut off before its signal handler was installed (or killed outright) writes no coverage and
the 90% gate on `graftwood-server/src/main.rs` had about 1% of margin.
