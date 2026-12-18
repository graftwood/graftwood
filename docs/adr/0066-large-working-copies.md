# 0066: Working copies of thousands of files

Status: Accepted. Roadmap: D.8. Proposed while doing D.8 and accepted after review.

## Context

The comparison with git (ADR 0064) found that committing one changed file in a 10,000-file checkout took 312 ms against git's 42 ms, and that a full checkout took about three times git's clone. Profiling showed:

- `gw commit` always scanned the whole working copy, even when a path was named, and after a fresh checkout every file is within the racy window (its stat was recorded within two seconds of its modification time), so each was read and hashed, and each re-recorded in its own SQLite transaction.
- The checkout's write phase was sequential and did a lot per file: an extra open and `utimens` on every cache read to refresh its recency, a second hash of content the cache had just verified, a `chmod` and two `stat`s by path, and a check of every directory above the file for every file.

## Decision

- **A commit that names paths scans only those paths** (`WorkingCopy::status_within`): the tracked files at or under them (an indexed range query on the state database), and untracked files only inside the named directories, with the ignore rules of every directory above. `gw commit PATH` and the `git add FILE && git commit` it competes with now cost the same kind of work. A commit with no paths still scans everything, as `git commit -a` does.
- **Refreshed stats are written in one transaction** instead of one each.
- **The checkout writes files in parallel** (up to eight threads, each taking a run of neighbouring files), reading from the cache the fetch just filled, and fetching any blob that is not there afterwards on the one connection. Directories are checked once per thread; the ID the cache has already verified is not recomputed; the file's size and time come from the open handle. The checks that stop a repository writing through a symlink are unchanged.
- **The cache renews a file's modification time at most once a minute** per object, not at every read. That time is what a restart takes recency from, so a minute's error in it is harmless.
- **Fetching uses eight connections** (`FETCH_THREADS`) instead of four.

What does not change: the working copy still never trusts a file's time over its content. The racy window stays at two seconds, because a filesystem with whole-second timestamps needs it.

## Consequences

- On the benchmark machine a 10,000-file checkout went from 2.3 s to about 1.1 s and committing one named file from 312 ms to a few milliseconds (`benchmarks/README.md`).
- What remains of a full checkout is mostly fetching: 10,000 small requests, each with its own file written to the client's cache. A batched fetch (`GetBlobs`) would need the cache and daemon tiers to serve it too, and is left for later.
- A checkout of many files now uses several threads; a machine with one core is not slower than before.
