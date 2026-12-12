# Plan: Relicense under Apache-2.0 by clean-room replacement

- **Status:** In progress
- **Decision:** [`../adr/0006-license-and-contribution-model.md`](../adr/0006-license-and-contribution-model.md)
- **Records:** [`../relicensing/`](../relicensing/README.md)

## Goal

Replace every line still written by the second contributor with an independent rewrite, then relicense the whole
project under Apache-2.0 in one pull request. Nothing about the license changes until the gate below passes.

**The gate:** `.github/scripts/authorship.sh 'Steven Enamakel' --exceptions docs/relicensing/exceptions` prints `total 0`, and each replaced file has a record in
`docs/relicensing/`. The license text itself (`LICENSE`) is ignored; it is replaced by the Apache-2.0 text in the
switch.

Baseline on 2026-12-11, from `authorship.sh ... --summary`: **9,035 expressive lines in 170 files** (12,648 lines
in 220 files counting everything, with `--all`).

**What counts.** A blank line, a line of only closing punctuation, a `use`, `mod`, or `extern crate` declaration, and an
attribute line (`#[derive(..)]`, `#![allow(..)]`), and in TypeScript an `import` line or a `"use client"` directive, a closing JSX tag,
and a Markdown code fence are functional, not creative: two programs that use the same
types import the same names and derive the same traits. The gate leaves them out by default and the script has
`--all` to count them. Everything else counts, including every comment and doc comment, a manifest line, and a line of
prose. A functional line left standing in a file whose expressive lines are all replaced stays as it is; it is not
re-authored to satisfy the tool.

## Non-goals

- Rewriting what the maintainer wrote. It is the maintainer's to license as they choose.
- Rewriting vendored or generated material that was never original to the contributor (the shadcn/ui components,
  which are MIT-licensed and keep their notice). They are reviewed, not rewritten.
- A contributor license agreement. See the ADR.

## The clean room

Independence is shown by separating who reads the original from who writes the replacement, and by checking
the result against the original.

| Role | Who | May read the original | Does |
| --- | --- | --- | --- |
| **Specifier** | the maintainer's agent that has read the code (this session, tainted) | yes | Writes a behavior specification in new words, and new black-box tests derived from it. Never writes a replacement. |
| **Implementer** | a fresh agent with no prior context | **no** | Writes the replacement from the specification and the tests alone, in an isolated copy of the tree. |
| **Reviewer** | the specifier, then the maintainer | yes | Runs the similarity check, reads each flagged run, writes the record, deletes the original. |

### What a specification contains, and does not

- **It contains:** what each public item is for, observable behavior (inputs, outputs, errors, ordering, limits),
  file and wire formats and the constants they need, invariants, the commands a binary accepts and what they print,
  and the public signatures an interface needs to compile against the rest of the tree (names, types, derives that
  callers rely on). A format or an interface is functional and has to be reproduced.
- **It does not contain:** code, pseudocode in the original's shape, its comments or documentation text, its private
  helpers and their names, its internal structure, or its test text. A description is written from what the code
  does, not by transcribing it.
- **Tests** for the replacement are new, written from the specification, and exercise behavior through the public
  interface. The original tests are expression too, and are replaced in the same package; they are never shown to
  the implementer.

### The isolated tree

The implementer works in a directory that has **no git history and none of the originals**:

```sh
# from the repository root, at the commit being worked on
scratch=$CLAUDE_JOB_DIR/tmp/clean/WPN        # any directory outside the repository
rm -rf "$scratch" && mkdir -p "$scratch"
git archive HEAD | tar -x -C "$scratch"
# remove every file this package replaces, and cut the second contributor's hunks out of mixed files
xargs -a work-items/WPN.remove rm -f
```

- A file the second contributor wrote **mostly** (at least half of its lines) is removed whole, and the
  implementer writes it from the specification.
- A **mixed** file keeps the maintainer's lines; the contributor's hunks are cut out (usually whole functions or
  items), leaving the rest to compile around a hole, and the specification describes what the hole must do.
- The implementer is told in its brief to work only inside the directory, never to read the repository it was copied
  from, to run no `git` command against it, and to report every file it read outside the directory (there should be
  none) and every file it created.
- The specification and the new tests are copied into the directory. The implementer makes them pass, and the rest
  of the tree's tests and `cargo clippy`, with the four contract commands of `AGENTS.md`.

### Review

1. Copy the replacement files into the repository on a branch.
2. For each replaced file: `.github/scripts/similarity.py ORIGINAL REPLACEMENT`, with the original read from
   history (`git show BASE:PATH`). It reports the share of shared token runs and every common run of 25 tokens or more,
   and exits 1 above 20% or a run over 40 tokens.
3. Read each flagged run. A signature, a derive list, an import, a constant a format fixes, or a one-line idiom is
   expected; write down which. A run that is body logic, a comment, or a name that carries no function is not: send
   the file back to a **new** implementer with the run described as a requirement to avoid, not quoted.
4. Write the record (below), delete the original, run `authorship.sh` and the full checks, open the pull request.

### The record, per package

`docs/relicensing/records/WPN-name.md`, one per work package, listing for each file: how it was replaced (whole or
hunks), the specification it came from, the implementer (the agent, the date, the brief), the files the implementer
reported reading, the similarity output, and the reviewer's note on each flagged run. The record is part of the
evidence, so it states what was done and does not say more than that.

## Work packages

Lines are the second contributor's expressive lines, from the baseline.

| Id | What | Files | Lines | Notes |
| --- | --- | --- | --- | --- |
| WP0 | The tools, this plan, the records directory | 4 | 0 | `authorship.sh`, `similarity.py`, their tests |
| WP1 | `docs/research/` notes | 6 | 1,706 | Delete. Write a short new background note from public sources, never from the originals. |
| WP3 | `graftwood-proto` | 29 | 797 | The pilot: small, foundational, and what Grafthub links first. |
| WP4 | `graftwood-core` | 25 | 1,288 | Frame, tree, changeset encoding; hashing; root-tree derivation; fragments of the log and errors; tests. |
| WP5 | store, server, daemon, cache, tier, listen | 22 | 654 | Mostly the server's HTTP layer, the API tests, and small fragments. |
| WP6 | the CLI and client (`crates/graftwood`) | 21 | 1,152 | The client, the working copy, clone and import, the CLI, the error type, and tests. |
| WP7 | `benchmarks/` | 18 | 794 | The harness, both backends, the report, the scenarios. |
| WP8 | `apps/web` | 20 | 662 | The Next.js pages and `lib/server.ts`; the shadcn components are reviewed and kept. |
| WP2 | CI, release, and scripts | 8 | 544 | After the code, because they run the checks. Rewritten from a description of the jobs. |
| WP9 | specs, ADRs, README, CONTRIBUTING, AGENTS.md, root files | 23 | 1,438 | The data-model, architecture, and API specs are the specifier's inputs, so they are rewritten first, in new words, before they are shown to anyone. |
| WP10 | **the switch** | many | 0 | `LICENSE`, `NOTICE`, every `license` field, the packaging metadata, the notices, the recipes, the deny list, the site's footer, the release notes. Only when the gate passes. |

### Order

WP0, then WP3 as the pilot and a review of the process, then WP1, WP4, WP5, WP6, WP7, WP8 (any of these may proceed in
parallel once WP3 has shown the process works, since each is its own isolated tree and its own pull request), then WP9, WP2,
and WP10 last. Each package is a stacked pull request that carries its record and ends with the originals deleted and the
tests passing. WP9's specifications are rewritten before they are used as input.

### Mixed files and tests

- A file with fewer than half of its lines from the second contributor is handled by hunks, as above.
- A test file that interleaves their tests with the maintainer's is handled the same way. Their tests are cut out,
  and the new black-box tests come from the specification.
- Coverage must not fall: the per-file 90% floor applies to the replacements.

## Risks

- **Taint of the specifier.** The agent that writes the specification has read the original. That is the role: the
  specification is a description, checked for transcription by the reviewer, and no code or comment is carried across.
- **Convergence.** Two honest implementations of one interface are alike where the interface forces it. The
  similarity check is the guard, and flagged runs are read, not only counted.
- **Cost.** About 9,000 expressive lines, a third tests and a sixth documentation. It runs over many pull requests, and a
  package is not done until its original is deleted and the gate for it is clean.
- **What this does not settle.** Whether an employer holds rights in the earlier work, and whether the earlier,
  released GPL versions can be left as they are (they can; they are not recalled). A lawyer decides those.

## Tasks

- [x] WP0. The tools, this plan, the directory (`authorship.sh`, `similarity.py`, tests).
- [x] WP3. `graftwood-proto` (the pilot): [record](../relicensing/records/WP3-proto.md). Lessons: a pure-interface crate converges on
  the interface by necessity, so the gate takes an exceptions list of interface-forced lines
  (`docs/relicensing/exceptions`) and the similarity review is by reading flagged runs; two revision passes were needed.
- [x] WP1. The research notes: [record](../relicensing/records/WP1-research.md).
- [x] WP4a. The engine's kernel modules: [record](../relicensing/records/WP4a-core-kernel.md).
- [x] WP8. The web app: [record](../relicensing/records/WP8-web-app.md).
- [ ] WP4b, WP5, WP6, WP7, WP9, WP2.
- [ ] WP10. The switch, when `authorship.sh` reports 0.
