# 0064: Measuring gw against git

Status: Accepted. Roadmap: 8.11. Proposed while building Phase 8 and accepted after review.

## Context

graftwood claims to suit a centralized, always-online, mostly-automated workload better than git. A claim like that needs numbers a reader can check, shown where the reader first looks (the README), and honest about what they do not show.

## Decision

`graftwood-compare` runs the same four jobs on both tools, on the same synthetic repositories, on one machine, and draws the result:

- **Jobs:** import a repository, clone everything, commit one changed file, clone one directory. Each is something a CI job, an agent or a person does constantly.
- **Repositories:** 1,000 and 10,000 files of 4 KiB (compressible text, every file different) in 50 top-level directories. Generating them is not timed.
- **Systems:** the real `git` (user and system configuration ignored, automatic gc off, `file://` for clones, a partial sparse clone for the one-directory job because that is git's answer to it); a graftwood server in memory; and the same server durable (SQLite and a blob directory, every write synced). The chart's ratio compares the durable server with git, because git also writes to disk. The memory server is shown to separate the cost of durability from the cost of the design.
- **Method:** each command is run several times from a fresh state, the median is charted, and `benchmarks/results.json` keeps every timing so the spread is visible. `benchmarks/README.md` states the methodology, the machine and what the numbers do not show, and is generated from the same data as the chart.
- **Output:** `benchmarks/comparison.svg`, embedded in the README. The chart is drawn by code from the data, so it cannot drift from the measurements; `--render-only` redraws it from `results.json`.

Tests check that both tools run all four jobs on a tiny repository, and that the chart and page are drawn correctly from data (every job, system and ratio; a ratio below one is shown as such, since gw is not faster at everything).

## Consequences

- The first run (before D.7 and D.8) showed `gw` behind on three of four jobs; the chart was refreshed after those fixes, and the first run's data is in the history of `benchmarks/results.json`. It remains provisional until D.9 (batched fetches) lands; rerun the comparison then.
- The numbers are one machine's, with client and server on loopback. They show shape, not what a deployment will do, and the methodology page says so.
- Comparing only where graftwood is built to be good is a bias; the page names what git is better at (long histories, offline work, branching, smaller transfers through delta compression).
- Re-running takes minutes and is manual; the committed numbers are as of the commit that produced them, recorded in the file.
