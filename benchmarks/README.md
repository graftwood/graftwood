# gw against git

![Graftwood against git on synthetic repositories](comparison.svg)

Regenerate with `cargo run --release -p graftwood-bench --bin graftwood-compare -- --out benchmarks` (about ten minutes). `results.json` holds every timing; `--render-only` redraws the chart and this page from it.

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
| Commit one changed file | Edit a file, `git add` it, `git commit` | Edit a file in a checkout, `commit` (which scans for changes, uploads the blob and creates the changeset on the server) |
| Clone one directory | `git clone --filter=blob:none --sparse`, then `git sparse-checkout set d7` (a partial sparse clone, git's answer to the same job) | A checkout limited to `d7` |

### The three systems

- **git:** the real `git`, with the user and system configuration ignored and automatic gc off, on the same disk.
- **gw (memory):** a graftwood server keeping everything in memory, over loopback TCP, driven by the real client library. Nothing is written to disk by the server.
- **gw (durable):** the same server on SQLite (every transaction synced) and a blob directory (every file synced), as it runs in production. The ratio column in the chart compares this one with git, because git also writes to disk.

## What this does and does not show

- The server and the client share one machine, so there is no network latency and no bandwidth limit. A real deployment adds both, which hurts a full clone of a big repository more than a sparse one, and gw's daemon and cache (not used here) take it back.
- git's delta compression makes its clones smaller than gw's transfers; this measures time, not bytes.
- A repository of 4 KiB files in one commit is the case a monorepo import and a CI checkout look like. It says nothing about git's strengths: long histories, branching, offline work.
- **Syncing is not the same on every system.** On macOS, Rust's `sync_all` (which graftwood uses for every blob file and every SQLite commit) flushes the drive's own cache, while git's `fsync` does not, so on a Mac the durable server does more work per write than git does. Linux on a server disk is kinder to it. gw (memory) shows the design without that cost.
- **Every blob is synced on its own** when a durable server imports a repository, which is what makes the durable import slow; batching them is a known follow-up (roadmap D.7).

## Raw numbers

Milliseconds. *median* is what the chart shows; *min* and *max* are the spread.

### 1,000 files

| Job | System | median | min | max | runs |
|---|---|---:|---:|---:|---:|
| Import a repository | git | 415.3 | 401.7 | 427.7 | 5 |
| Import a repository | gw (memory) | 24.6 | 22.5 | 26.5 | 5 |
| Import a repository | gw (durable) | 6392.1 | 6325.1 | 6508.9 | 5 |
| Clone everything | git | 112.6 | 108.8 | 263.2 | 5 |
| Clone everything | gw (memory) | 234.9 | 225.6 | 244.1 | 5 |
| Clone everything | gw (durable) | 256.8 | 228.0 | 298.5 | 5 |
| Commit one changed file | git | 30.6 | 29.9 | 50.4 | 5 |
| Commit one changed file | gw (memory) | 28.2 | 25.4 | 36.2 | 5 |
| Commit one changed file | gw (durable) | 61.7 | 58.9 | 86.8 | 5 |
| Clone one directory | git | 75.6 | 74.6 | 81.8 | 5 |
| Clone one directory | gw (memory) | 6.8 | 6.6 | 7.3 | 5 |
| Clone one directory | gw (durable) | 6.6 | 6.4 | 6.8 | 5 |

gw (durable) against git, git ÷ gw (above ×1 gw is faster, below it slower): import a repository ×0.06, clone everything ×0.44, commit one changed file ×0.50, clone one directory ×11

### 10,000 files

| Job | System | median | min | max | runs |
|---|---|---:|---:|---:|---:|
| Import a repository | git | 3470.8 | 3453.6 | 3497.7 | 5 |
| Import a repository | gw (memory) | 170.9 | 170.2 | 177.5 | 5 |
| Import a repository | gw (durable) | 60881.0 | 52607.9 | 72439.6 | 5 |
| Clone everything | git | 757.7 | 732.3 | 2309.4 | 5 |
| Clone everything | gw (memory) | 2215.2 | 2206.6 | 2263.2 | 5 |
| Clone everything | gw (durable) | 2312.1 | 2260.4 | 2664.5 | 5 |
| Commit one changed file | git | 41.9 | 40.2 | 368.2 | 5 |
| Commit one changed file | gw (memory) | 273.5 | 190.3 | 299.9 | 5 |
| Commit one changed file | gw (durable) | 311.8 | 201.9 | 366.0 | 5 |
| Clone one directory | git | 103.1 | 102.9 | 103.6 | 5 |
| Clone one directory | gw (memory) | 46.5 | 46.2 | 54.5 | 5 |
| Clone one directory | gw (durable) | 47.0 | 47.0 | 47.3 | 5 |

gw (durable) against git, git ÷ gw (above ×1 gw is faster, below it slower): import a repository ×0.06, clone everything ×0.33, commit one changed file ×0.13, clone one directory ×2.2

