# gw against git

![Graftwood against git on synthetic repositories](comparison.svg)

Regenerate with `cargo run --release -p graftwood-bench --bin graftwood-compare -- --out benchmarks` (about twenty minutes, most of it the durable import of 10,000 files). `results.json` holds every timing; `--render-only` redraws the chart and this page from it.

## What was measured

- **Machine:** Apple M4, 10 cores, macos aarch64.
- **git:** git version 2.54.0 (Apple Git-157). **gw:** graftwood 0.1.0.
- **Repositories:** synthetic, of 1,000 and 10,000 files of 4 KiB each (compressible text, every file different) in 50 top-level directories. Generating them is not timed.
- **Runs:** each command 5 times, fresh each time; the chart shows the median.

### The four jobs

| Job | git | gw |
|---|---|---|
| Import a repository | `git init`, `git add -A`, `git commit` in a directory that already holds the files | Upload every file over four connections, create one changeset holding them all, land it |
| Clone everything | `git clone file://…` of the imported repository | A complete checkout from the server with an empty client cache (fetch trees, then blobs, write the files and the working-copy state) |
| Commit one changed file | Edit a file, `git add` it, `git commit` | Edit a file in a checkout, `gw commit FILE` (which looks only at that file, uploads the blob and creates the changeset on the server) |
| Clone one directory | `git clone --filter=blob:none --sparse`, then `git sparse-checkout set d7` (a partial sparse clone, git's answer to the same job) | A checkout limited to `d7` |

### The three systems

- **git:** the real `git`, with the user and system configuration ignored and automatic gc off, on the same disk.
- **gw (memory):** a graftwood server keeping everything in memory, over loopback TCP, driven by the real client library. Nothing is written to disk by the server.
- **gw (durable):** the same server on SQLite (every transaction synced) and a blob directory (every file synced), as it runs in production. The ratio column in the chart compares this one with git, because git also writes to disk.

## What this does and does not show

- The server and the client share one machine, so there is no network latency and no bandwidth limit. A real deployment adds both, which hurts a full clone of a big repository more than a sparse one, and gw's daemon and cache (not used here) take it back.
- git's delta compression makes its clones smaller than gw's transfers; this measures time, not bytes.
- A repository of 4 KiB files in one commit is the case a monorepo import and a CI checkout look like. It says nothing about git's strengths: long histories, branching, offline work.
- **Syncing is not the same on every system.** gw (durable) does not answer until the data is on the drive: each uploaded batch of blobs is pushed to disk and ends with one flush of the drive's own cache (ADR 0065), and every SQLite commit is synced. git, by default, does not sync the loose objects it writes at all. So the durable server does more work per write than git does; gw (memory) shows the design without it. On macOS a flush of the drive's cache is slow, so a Mac is a harsh place for the durable server, and Linux on a server disk is kinder.
- **A full clone is many small requests** (every blob is its own fetch and its own file in the client's cache), where git streams one pack. That is the job where gw is least ahead. A batched fetch would close the gap (roadmap D.9).

## Raw numbers

Milliseconds. *median* is what the chart shows; *min* and *max* are the spread.

### 1,000 files

| Job | System | median | min | max | runs |
|---|---|---:|---:|---:|---:|
| Import a repository | git | 416.8 | 398.9 | 420.1 | 5 |
| Import a repository | gw (memory) | 6.3 | 6.2 | 7.2 | 5 |
| Import a repository | gw (durable) | 295.1 | 288.3 | 307.0 | 5 |
| Clone everything | git | 108.2 | 107.1 | 254.6 | 5 |
| Clone everything | gw (memory) | 106.9 | 106.5 | 108.3 | 5 |
| Clone everything | gw (durable) | 112.3 | 111.6 | 133.5 | 5 |
| Commit one changed file | git | 60.1 | 59.7 | 62.5 | 5 |
| Commit one changed file | gw (memory) | 0.3 | 0.3 | 0.4 | 5 |
| Commit one changed file | gw (durable) | 30.9 | 29.8 | 46.0 | 5 |
| Clone one directory | git | 74.1 | 73.3 | 75.0 | 5 |
| Clone one directory | gw (memory) | 4.7 | 4.4 | 5.3 | 5 |
| Clone one directory | gw (durable) | 4.9 | 4.5 | 5.2 | 5 |

gw (durable) against git, git ÷ gw (above ×1 gw is faster, below it slower): import a repository ×1.4, clone everything ×0.96, commit one changed file ×1.9, clone one directory ×15

### 10,000 files

| Job | System | median | min | max | runs |
|---|---|---:|---:|---:|---:|
| Import a repository | git | 3554.3 | 3479.9 | 3649.2 | 5 |
| Import a repository | gw (memory) | 58.4 | 57.2 | 60.0 | 5 |
| Import a repository | gw (durable) | 727.0 | 698.8 | 815.1 | 5 |
| Clone everything | git | 767.2 | 743.4 | 2377.8 | 5 |
| Clone everything | gw (memory) | 1021.5 | 1012.6 | 1081.6 | 5 |
| Clone everything | gw (durable) | 1066.0 | 1059.2 | 1095.4 | 5 |
| Commit one changed file | git | 40.2 | 39.5 | 234.8 | 5 |
| Commit one changed file | gw (memory) | 0.4 | 0.4 | 0.6 | 5 |
| Commit one changed file | gw (durable) | 31.8 | 30.9 | 36.8 | 5 |
| Clone one directory | git | 104.7 | 103.0 | 105.5 | 5 |
| Clone one directory | gw (memory) | 24.4 | 24.1 | 24.4 | 5 |
| Clone one directory | gw (durable) | 25.3 | 25.0 | 25.6 | 5 |

gw (durable) against git, git ÷ gw (above ×1 gw is faster, below it slower): import a repository ×4.9, clone everything ×0.72, commit one changed file ×1.3, clone one directory ×4.1

