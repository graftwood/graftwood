# Benchmarks: git history in and out

The `git-import` and `git-export` scenarios of `graftwood-bench`, measured
against git's own tools. The harness, the fixture, the other scenarios, and
how to read any of these numbers are in [`README.md`](README.md).

## Importing git history

`git-import` builds a git repository whose history has one commit for each file
of the fixture (commit `k` adds file `k` and rewrites file `k / 2`, so 1,000
files is 1,000 commits and 10,000 files is 10,000), with `git fast-import`
before the clock starts. Git's side is `git fast-export main`, reading the same
history out and discarding it, which is the least work a tool that wants every
commit and every change must do. Graftwood's is `gw git import` of that
repository into an empty server. Apple Silicon laptop, release build, 4 KiB
files, 10 directories, measured 2026-12-05 (3 runs at 1,000 commits, 2 at
10,000):

| | git `fast-export` | Graftwood | per commit | durable | per commit |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1,000 commits | 43.4 ms | 263.6 ms | 0.26 ms | 10,979 ms | 11.0 ms |
| 10,000 commits | 721.7 ms | 5,389 ms | 0.54 ms | 117,615 ms | 11.8 ms |

**An import is not faster than git's export, and the durable one is much
slower.** Neither was expected to be: git's export reads objects from a pack and
writes a stream, and an import has to create a changeset on a server for every
commit. The numbers say where the time goes:

- **In memory, about half a millisecond a commit.** The cost follows the
  size of the directories a commit changes, not the history: it rose from 0.26
  to 0.54 ms as directories went from 100 to 1,000 files, because each commit
  reads, parses, and compares the trees of the directories it touched. The
  first version took 1.17 ms a commit at 10,000: it cloned every entry of a
  directory into a map for each commit and hex-encoded each id one `write!` at a
  time, and fixing those made it 2.2 times faster. A dry run, which does
  everything but write, is about two thirds of the total.
- **Durable, 11 to 12 ms a commit on this laptop, and flat.** Every changeset
  names the one before it, so changesets are created one at a time, and each is
  flushed before the server answers (the objects, then the metadata). That is two
  flushes at about 5 ms each here, and it is what a lone durable commit costs too
  (21 ms in [the results table](README.md#results)). It grew linearly: a 100,000-commit
  history would have taken about twenty minutes against a durable server on this
  laptop, where a flush is expensive. On Linux (below) a flush is cheap and the
  same import costs about 1 to 2 ms a commit.

  **That was the case until chain creation** ([spec](../docs/specs/graftwood-chain-creation.md)),
  which sends a run of changesets, each the child of the one before, as one request and one
  flush, and which `gw git import` uses for everything after the root, 100 at a time. Measured
  on the same laptop (release build, 3 runs at 1,000 commits and 2 at 10,000), the durable
  import fell from 11,179 ms to 422 ms at 1,000 commits (about 0.4 ms a commit) and from
  117,615 ms to 8,141 ms at 10,000 (0.8 ms a commit); in memory, where there is no flush to
  share, from 260 ms to 233 ms. The durable import is now about as fast per commit as the
  in-memory one was. The Linux table below was measured before the change.

### Importing git history on Linux

From the `Benchmarks (Linux)` job on the pull request that added this scenario
(`ubuntu-latest`, a shared runner; 1,000 commits with 5 runs and 10,000 with 3).
Two runs of the job, on two pushes of the same code, differed by up to 1.5 times
(the 10,000-commit import in memory took 7.7 s in one and 11.5 s in the other),
so the second run's medians are below and the first's are in parentheses:

| | git `fast-export` | Graftwood | per commit | durable | per commit |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1,000 commits | 59.8 ms (49.2) | 431 ms (272) | 0.43 ms (0.27) | 1,120 ms (641) | 1.1 ms (0.64) |
| 10,000 commits | 1,381 ms (1,033) | 11,455 ms (7,721) | 1.1 ms (0.77) | 19,381 ms (12,085) | 1.9 ms (1.2) |

The durable import is 2 to 3 times the in-memory one here, not 40, because a
flush on the runner's disk costs a fraction of a millisecond. Git's export is
still 6 to 8 times faster than the in-memory import. The in-memory per-commit
cost is higher at 10,000 than on the laptop, which fits the shared runner being
slower at the work that follows directory size.

Importing is a one-time cost per repository, and an incremental run (after the
first) pays only for the new commits. No budget in `--check` covers this
scenario, because the figure that matters, the cost per commit, has no git
counterpart to be relative to.

## Exporting to git

`git-export` is the way back out. Both sides write the same history of one
commit per fixture file (commit `k` adds file `k` and rewrites file `k / 2`) into
an empty bare repository. Git's side is `git fast-import` fed a stream built
before the clock starts, which is the least work a tool that writes those
commits through git can do, and is what `gw git export` itself runs underneath.
Graftwood's is `gw git export --init` of the history `gw git import` had put in
the server, with the import done before the clock starts. Apple Silicon laptop,
release build, 4 KiB files, 10 directories, measured 2026-12-05 (3 runs at 1,000
commits, 2 at 10,000):

| | git `fast-import` | Graftwood | per commit | durable | per commit | durable / git |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 commits | 147 ms | 422 ms | 0.42 ms | 480 ms | 0.48 ms | 3.3 |
| 10,000 commits | 4,295 ms | 7,270 ms | 0.73 ms | 7,318 ms | 0.73 ms | 1.7 |

**An export costs about twice a plain `fast-import`, and durability is free.**
Export only reads the server, so the durable server (which makes every write
expensive, as [importing](#importing-git-history) shows) costs it nothing: the
two columns differ by under 15%. What it adds over writing the commits is
reading them: two requests a commit (the changeset, then its blobs), and the
per-commit work `fast-import` does for a commit that rewrites a directory of up
to 1,000 files, which grows the git side from 0.15 to 0.43 ms a commit and is why
the ratio falls as the history grows. A history of 100,000 commits would take
about twelve minutes at this rate. The budget in `--check` (the durable export at
most 8 times git, for a fixture of 1,000 files or more) guards the export path;
it is the one budget whose denominator is the same operation, because writing
commits is something git does too.

Exporting into the repository a history was imported from is a different
operation: it finds each original commit already there and writes only notes, so
its cost is the reads, not the writes.

### Exporting to git on Linux

From the `Benchmarks (Linux)` job on the pull request that added this scenario
(`ubuntu-latest`, a shared runner; 1,000 commits with 5 runs and 10,000 with 3).
Two runs of the job, on two pushes of the same code, differed by up to 1.2 times
(10,000 commits: 9.7 s in one, 10.6 s in the other), so the second run's medians
are below and the first's are in parentheses:

| | git `fast-import` | Graftwood | durable | durable / git |
| --- | ---: | ---: | ---: | ---: |
| 1,000 commits | 405 ms (367) | 503 ms (525) | 523 ms (565) | 1.3 (1.5) |
| 10,000 commits | 6,157 ms (7,168) | 9,665 ms (10,554) | 10,053 ms (10,784) | 1.6 (1.5) |

On the runner the export is 1.3 to 1.6 times a plain `fast-import`, closer than
on the laptop (1.7 to 3.3), because there `git` itself is slower (a commit that
rewrites a directory of 1,000 files costs 0.6 ms) and so is the same work on
either side. Durable and in-memory are again within 5%, which is the point:
export reads the server and writes only the git repository. The budget in
`--check` (8 times git) passed with a wide margin.

The bytes a commit sends, against git's pack for the same commit, are reported by the main
benchmark and explained in [Commit size](README.md#commit-size).
