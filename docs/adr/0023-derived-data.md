# 0023: Derived-data framework

Status: Proposed. Roadmap: 4.1 and 4.2. Chosen by Claude while building Phase 4, awaiting confirmation.

## Decision
- **A derived type is a Rust type** (`DerivedType`) with a kind name, a version, an encoding, and a `compute` that takes the changeset and its parents' values. Values are stored through the existing `DerivedStore` (ADR 0012), keyed by repository, kind, version and changeset.
- **Recursive from parents, computed iteratively.** Asking for a value computes whatever ancestors lack one, oldest first, with an explicit stack, and writes each back. One request computes at most `Limits::max_derive_steps` changesets (default 100,000). A longer gap fails and keeps its progress, so repeating the call finishes it. Backfilling goes oldest first and never hits the limit.
- **Lazy by default, eager by choice.** `Server::with_eager::<T>()` computes a type as each changeset is created. Eager work is best effort: a failure is logged and the value is computed lazily later, so creating a changeset can never fail because of derived data.
- **Versions coexist.** A new version of a type is a new key space. Old values stay until removed, so a new version can be backfilled while the old one serves.
- **Unreadable stored values are recomputed** and overwritten, so damaged derived data heals instead of failing queries. Derived data is never the source of truth: everything can be recomputed from changesets and blobs.
- **Tooling** (`backfill`, `verify`, `recompute`) walks the changeset log in sequence order. A parent is always logged before its children, so each step finds its parents' values ready, and progress is a log position that can be resumed.

## Why
Defining each type from its parents' values is what lets derived data be computed incrementally, in any order, on demand, and in parallel. Keeping the framework in the server (not the store) lets types read trees and blobs. Doing it iteratively matters because histories are hundreds of thousands of changesets deep.

## Consequences
- Types must be deterministic: the same inputs give the same bytes. `verify` relies on it.
- A type's value for a changeset can only depend on that changeset, its ancestors and their content.

## Operations
`graftwood-server derive backfill|verify|recompute KIND REPO` runs the tooling against the stores (task 4.9). `[derived] eager` in the configuration chooses which types are computed as changesets arrive. The default is `skip-list` and `path-index`, which are cheap, and `blame` and `copies` are off because they read file contents.
