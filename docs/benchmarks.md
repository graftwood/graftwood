# Benchmarks

`graftwood-bench` measures the design targets: about **30,000 merged changes a day** (0.35 a second, on average), about **25 million CI checkouts a day** (289 a second) and a cache **hit rate above 99%**. It builds a server (SQLite and a blob directory), a cache and one daemon per simulated node in one process, over loopback, and drives them through the client library as jobs do (ADR 0061).

```
cargo build --release -p graftwood-bench
target/release/graftwood-bench all                      # a table; exit 1 if a target is missed
target/release/graftwood-bench merge --writers 16 --seconds 30
target/release/graftwood-bench checkout --files 5000 --jobs 8
target/release/graftwood-bench hit-rate --nodes 32 --ci-jobs 400
target/release/graftwood-bench all --json > bench.json
```

Options: `--seconds` (each timed run), `--files`, `--dirs` and `--file-bytes` (the repository), `--writers`, `--jobs` (concurrent checkouts), `--warm` (warm single checkouts to time), `--ci-jobs` and `--nodes` (the hit-rate run). Use a release build: debug numbers mean nothing. Temporary data goes under the system temporary directory and is removed at the end, which for thousands of files takes a while.

## What each number means

**merge.** N writers each upload a file, create a changeset on the current tip of `main` and land it, on different paths, as independent agents do. *per_second* is landings completed, *headroom* is that divided by the target, *rebased* counts landings that had to be replayed on a newer `main`, *retried* counts lost races absorbed inside a landing. Latency is the whole upload, create and land.

**checkout.** A complete checkout through a daemon into a new directory with a new client cache, as a CI job on a node would do it. *cold* is the first, with an empty daemon; *warm* is p50 and p95 once the daemon has the revision; *per_second* is how many complete per second with `--jobs` at once. *daemons_needed_for_target* is the target rate divided by what one daemon sustained here, a sizing estimate and not a promise: it assumes every job checks out every file, and sparse and virtual checkouts (`gw checkout --sparse`, `gw mount`) read a fraction of that.

**hit-rate.** Jobs spread over the nodes check out the tip while a new revision lands every ten, after every node has checked out once (hit rate is a steady-state figure, not a cold start). The daemon is held to 99%. The cache is reported against a *ceiling*: it sees an object the first time any node wants it and every later node after that, so with N nodes it can answer at most (N−1)/N of the requests for new objects. With 8 nodes that is 87.5%, and the run measures exactly that, which is the design working: reaching 99% takes 100 nodes sharing a cache, as a fleet has.

## A reference run

Apple M4 laptop, 10 cores, macOS, release build, repository of 5,000 files of about 4 KB in 200 directories, 10 s runs, 16 writers, 8 jobs, 8 nodes. macOS flushes the drive on every commit (`fullfsync`), so it is a pessimistic machine for anything that commits often; expect Linux on a server disk to do better.

| | Measured | Target |
|---|---|---|
| Landings, 16 writers | 3.1 a second (270,000 a day), p50 3.1 s, p95 13 s | 0.35 a second: 9× headroom |
| Landings, 1 writer (2,000-file repository) | 22.6 a second, p50 44 ms | |
| Landings, 4 writers (2,000-file repository) | 8.6 a second, p50 124 ms, p95 2.4 s | |
| Checkout of 5,000 files | cold 1.2 s, warm p50 0.72 s, p95 0.77 s (before ADR 0066: 1.9 s, 1.4 s, 1.5 s) | |
| Checkouts at once, 8 jobs | 0.7 a second per daemon | 289 a second fleet-wide |
| Daemon hit rate | 99.95% | above 99% |
| Cache hit rate, 8 nodes | 87.5% (the ceiling for 8 nodes) | above 99% at 100 or more nodes |

## The soak

`graftwood-bench soak --seconds 1800` runs the fleet under steady mixed load (writers landing changes with a short pause, readers checking out the tip) and reports what changed with time: landing p95 in the first and last quarter, memory and open descriptors at the half-way mark and the end. It passes if nothing failed, median landing latency did not climb (last quarter within eight times the first, never less than 50 ms; the median, because one stalled disk flush decides the p95 of a short run), and neither memory nor descriptors grew through the second half beyond a loose bound (ADR 0063). A 40-second run on the reference machine: 239 landed, 20 checkouts, no errors, landing p95 1.7 s then 1.9 s, memory 20 then 21 MB, descriptors 102 then 55. `cargo test -p graftwood-bench` runs twelve seconds of it and takes a backup half way through, which it restores and checks; `.github/workflows/soak.yml` runs half an hour weekly.

## What the first run found

- **Landing throughput falls as writers are added**: 22.6 a second with one writer, 8.6 with four, about 3 with sixteen, and the slowest landings take seconds. Every landing is several SQLite commits (blob, trees, changeset, derived data, placements, the ref), each flushed to disk, serialised behind one connection, and a lost race redoes the rebase and its commits. The target is still met many times over, but a monorepo bursting with agents would see long tails. Batching the writes of a creation into one transaction, and not redoing work on a lost race, is the likely cure (roadmap D.4).
- **A checkout of a few thousand files was dominated by the client's own work**, about a quarter in fetching and three quarters in writing files one at a time. Writing them in parallel (ADR 0066) cut a 10,000-file checkout from 2.3 s to about 1.1 s; what remains is mostly the 10,000 fetches (roadmap D.9). One daemon is fast enough; the cost is per job.
- **The hit-rate targets hold in steady state and are structural for the cache**, as above.
