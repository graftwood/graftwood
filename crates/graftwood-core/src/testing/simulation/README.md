# The concurrency simulation

A deterministic simulation of several writers against the engine's in-memory stores. It exists
because the concurrency claims (writers conflict only on the same ref, a landing is retried to a
single landing, a ref never names a changeset whose objects are missing) are easy to test for the
interleavings someone thought of, and break on the ones nobody did.

## Design

- **One thread.** The engine takes `&mut self` for a write, so a race is not two calls at once; it
  is one writer's read-modify-write sequence spanning several calls with other writers' calls in
  between. A writer ([`writer.rs`](writer.rs)) is a small state machine that takes one engine call
  per step (read the tip, create a changeset, move the ref), and a seeded scheduler picks which
  writer steps next. Interleaving is the scheduler's choice, so it is reproducible.
- **Writers** are `Updater` (create, then `UpdateRef` with the tip it read, starting again on a
  conflict), `Lander` (create, then `Land`), and `Rebaser` (create, rebase onto the current tip,
  then `UpdateRef`). Each writes files only it writes, so a conflict is a lost race and never a
  merge conflict. Writers use only the public engine.
- **Faults** use the existing `FaultMode` points. One durable operation fails, before or after it
  takes effect; the harness reopens the repository from the same stores, as a restart does, and the
  writer asks the repository what its failed call did before it tries again. A landing that failed
  is looked up in the log by its message, and only repeated if it is not there.
- **Invariants** ([`check.rs`](check.rs)) run after every step against a model of what the writers
  were told, and return a typed [`Violation`] (the seed, the step, the invariant, what was found)
  on the first one broken. The seven are in `Invariant`; the seventh, checked at the end of a run, is that
  merging by line loses no editor's last landed edit (`WriterKind::Editor`).
- **A seed reproduces.** The generator is [`Rng`](types.rs), SplitMix64, written here rather than
  taken from a crate so that its sequence cannot change under a seed: its first outputs are pinned
  by a test.

## Public surface

`run(seed, &Config)` against fresh in-memory stores, `run_on(seed, &Config, objects, metadata)`
against stores the caller supplies (so a test can hand it one that misbehaves), and the types
`Config`, `WriterSpec`, `WriterKind`, `Report`, `Violation`, and `Invariant`. It is behind the
`testing` feature, like the rest of `graftwood_core::testing`.

## Rerunning a failing seed

The failure message starts `seed N: invariant ...`. Run it alone:

```rust
let violation = run(N, &config).unwrap_err();
```

with the same `Config` the failing test used (the writers, the steps, the fault). The fixed seeds
are in `crates/graftwood-core/tests/simulation.rs`, and `GRAFTWOOD_SIM_SEEDS=<count>` runs that
many instead of the default, for a longer search.

## What it does not check

- **Real concurrency.** There are no threads, so it cannot find a data race; the server's combiner
  and lock are covered by their own tests.
- **Invariant 6 is checked by consequence.** The log's size never shrinks or grows by more than a
  step can create, the positions of every changeset the refs reach are distinct and inside the log,
  and a reopen, which validates the log as it replays it, succeeds after every injected failure. It
  does not list every log record, because the engine has no position-to-id lookup.
- **Merge conflicts.** The writers never conflict by content, which the rebase tests cover.
