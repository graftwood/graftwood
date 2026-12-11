# Implementation plans

Plans turn an accepted specification into a reviewable sequence of small,
verifiable changes. They explain how to build the behavior; the linked
specification remains the source of truth for what the behavior must be.

Use the same kebab-case stem as the specification. A useful plan includes:

- a link to the accepted specification;
- the goal, non-goals, and assumptions relevant to implementation;
- ordered tasks with exact file paths;
- a failing test before each behavior change;
- the minimal implementation needed to pass that test;
- documentation and public-export updates;
- focused and full verification commands;
- a completion checklist updated as tasks land.

Prefer tasks that can be implemented and reviewed independently. Include short
code snippets when they remove ambiguity, but do not paste entire future files
into the plan.


## Plans

- [`graftwood-data-model.md`](graftwood-data-model.md) — the core data model, server
  routes, `gw` import / commit / clone, and the benchmark backend.
- [`graftwood-derived-data.md`](graftwood-derived-data.md) — generation numbers, skip
  lists, path history, and the `Log`, `Diff`, ancestry, and snapshot queries.
- [`graftwood-rebase-landing.md`](graftwood-rebase-landing.md) — `Rebase`, `Revert`,
  `Land` with its retry loop, and `gw commit` landing on contention.
- [`graftwood-persistence.md`](graftwood-persistence.md) — the filesystem object
  store, the SQLite metadata store, durable write ordering, crash recovery, and
  `graftwood-server --data-dir`.
- [`graftwood-client-daemon.md`](graftwood-client-daemon.md) — `gw status` and
  `gw update`, the daemon's proxy, filesystem watcher and journal, node-local
  object store, and snapshot boot.
- [`graftwood-git-ingestion.md`](graftwood-git-ingestion.md) — `gw git import`:
  first-parent import of a git repository through the `git` binary, with
  provenance metadata, resume, and a report of what was skipped.
- [`graftwood-git-export.md`](graftwood-git-export.md) — `gw git export`:
  deterministic, incremental export of a ref as a git branch through `git
  fast-import`, with the changeset-to-commit map in `refs/notes/graftwood`.
- [`graftwood-agent-skill.md`](graftwood-agent-skill.md) — the `graftwood` skill for
  coding agents: `npx skills add`, `gw skill print` and `install`, and the tests that
  keep it true to the commands and errors it names.
- [`graftwood-packaging.md`](graftwood-packaging.md) — `.deb`, `.rpm`, `.dmg`, and
  `.tar.gz` packages for Linux and macOS, built, checked on a clean system, and
  attached to each release with checksums and attestations.
- [`graftwood-network-tiers.md`](graftwood-network-tiers.md) — TLS in the clients,
  the regional `graftwood-cache`, load shedding in the server, Unix-socket
  listeners, and the single remote.
- [`graftwood-scale-hardening.md`](graftwood-scale-hardening.md) — a bounded
  `ListRefs`, a statement that refs are independent, a seeded simulation of
  concurrent writers, and a `CommitSize` benchmark.
- [`graftwood-restore.md`](graftwood-restore.md) — `gw restore PATH...`, which drops the local
  change to named paths, and the shorter `UpdateConflict` recovery it allows.
- [`graftwood-json-output.md`](graftwood-json-output.md) — `gw --json` for the working-loop
  commands, and a JSON error object with a machine-readable code.
- [`graftwood-chain-creation.md`](graftwood-chain-creation.md) — `CreateChain`, a run of changesets
  in one request and one flush, and `gw git import` using it.
- [`graftwood-git-continue.md`](graftwood-git-continue.md) — `gw git import` continuing from an
  export, so a team can export, push, take git commits, and import them.
- [`graftwood-distribution.md`](graftwood-distribution.md) — a Homebrew formula and an Arch
  `PKGBUILD` rendered from a release's checksums, and how to publish them.
- [`graftwood-agent-context.md`](graftwood-agent-context.md) — `gw commit --meta` and
  `GRAFTWOOD_AGENT_*` record which agent, model, session and task wrote a commit; `gw show` reads it back.
- [`graftwood-blame.md`](graftwood-blame.md) — line-level blame: which changeset last wrote each line of a
  file, a server-side query, and `gw blame`.
- [`graftwood-text-merge.md`](graftwood-text-merge.md) — line-level merge of a file both sides changed,
  in rebase, revert, and land.
- [`graftwood-access-control.md`](graftwood-access-control.md) — scoped, expiring bearer tokens that a server
  requires, `gw login`, and the tiers' part.
- [`graftwood-apache-relicensing.md`](graftwood-apache-relicensing.md) — replace the second contributor's lines by
  a clean-room rewrite, then relicense the project under Apache-2.0.
