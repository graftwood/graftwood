# graftwood

graftwood is an experimental, centralized version control system written in Rust. It is an independent implementation of the design Anthropic describes for its internal system, Scion, in [Redesigning source control](https://www.anthropic.com/research/redesigning-source-control). It is not affiliated with Anthropic. Scion's source is not public, so graftwood is built from that write-up alone.

**Status: early.** The data model, storage layer, server, regional cache and per-node daemon work and are tested, as do authentication, per-directory permissions, CI interfaces (webhooks, gates, queries without a checkout), operations (metrics, quotas, garbage collection, integrity checking, backup and restore) and example deployments. `gw` can check out (fully or sparsely), edit, commit, land, update with conflict handling, and answer history and blame questions, and ships an agent skill. Git import and export, signed `deb`/`rpm`/macOS `pkg` packages, apt/dnf repositories and the `graftwood-server` container image are built as well. See [`ROADMAP.md`](ROADMAP.md) for what is done and what is next, and [`docs/install.md`](docs/install.md) to install a release.

## The idea

Git is decentralized, but most large teams use it as a centralized system whose clients are almost all online CI jobs and agents. graftwood is built for that case:

- **Clients are always online.** They fetch on demand and keep a bounded local cache, not a full copy.
- **The server does the work.** Commits, merges and rebases happen server-side, so there is no push. History and blame are API queries.
- **Changesets, not commits.** A changeset stores the files changed relative to its first parent, plus content-addressed blob pointers. Blame, path history and the commit graph are derived data computed from changesets.
- **Immutable, content-addressed objects.** Any cache can serve a tree or blob without coordination, and there are no packfiles to maintain.
- **Sparse by design.** The working copy is optional. Sparse and virtualized checkouts are the main path.
- **Three tiers with identical RPCs:** a per-node daemon, a regional cache and the authoritative server.

## Architecture

```mermaid
flowchart LR
    subgraph node["Each node"]
        client["gw client, CI jobs, agents"]
        daemon["daemon<br/>shared per-node object store"]
        client -- "ObjectService RPC" --> daemon
    end

    subgraph region["Each region"]
        cache["cache<br/>tree and blob cache"]
    end

    subgraph core["Authoritative tier"]
        server["server<br/>changesets, merge, rebase,<br/>derived data"]
        meta[("Metadata store<br/>changeset log, refs,<br/>derived data<br/>SQLite today, Postgres later")]
        blobs[("Blob store<br/>local FS or S3-compatible")]
        server --> meta
        server --> blobs
    end

    daemon -- "same RPCs, on a miss" --> cache
    cache -- "same RPCs, on a miss" --> server
    client -. "writes: upload blobs,<br/>create changeset, land" .-> server
```

Reads go down the tiers and are answered by the nearest one that has the object. Every object is immutable and content-addressed, so a cache never needs to coordinate with the server. Tiering is strict: a daemon talks only to its regional cache, and a cache only to the server, which keeps a cache outage from overwhelming the server. The dotted line shows the write path, where the client sends file contents and the server creates the changeset and moves refs.

## How it compares with git

![Graftwood vs git on synthetic repositories: median time to import, clone, commit and sparse-clone, for repositories of 1,000 and 10,000 files](benchmarks/comparison.svg)

The same four jobs, run on both tools over the same generated repositories (files of 4 KiB) on one machine, median of five runs. [`benchmarks/README.md`](benchmarks/README.md) has the method, every run's timing and what the chart does not show. The picture is mixed, and this README says so on purpose:

- **Ahead:** importing a repository (×1.4 at 1,000 files, ×4.9 at 10,000, with every write synced to disk), committing one file (×1.9 and ×1.3) and cloning one directory of a large repository (×15 and ×4.1), the last because the client never asks for what it does not want.
- **Level, then behind, on a full clone:** equal at 1,000 files (×0.96) and slower at 10,000 (×0.72). Every blob is its own small request and its own file in the client's cache, where git streams one pack. A batched fetch would close it (roadmap D.9).
- **Fair warnings:** the server and client share one machine here, so network cost, which a daemon and cache exist to cut, is not in the picture; the durable server syncs more than git does by default (the methodology page says how); and these are one laptop's numbers, as of the commit that produced them.

## Layout

| Crate | Kind | Purpose |
|---|---|---|
| `crates/core` | lib | Objects, changesets, refs, derived-data trait |
| `crates/proto` | lib | The `ObjectService` RPC surface shared by all tiers |
| `crates/store` | lib | Storage traits and backends: memory, filesystem, SQLite and S3 |
| `crates/server` | lib + bin | Authoritative tier: creates, lands, merges, rebases and reverts changesets, and answers object queries |
| `crates/cache` | bin | Regional tree and blob cache |
| `crates/daemon` | bin | Per-node shared object store |
| `crates/cli` | bin `gw` | The client |

## Building

You need a recent stable Rust toolchain (edition 2024).

```sh
cargo build
cargo test
cargo clippy --all-targets
cargo fmt --check
```

CI also runs `cargo-deny` using [`deny.toml`](deny.toml).

## Installing

Releases are signed `deb`, `rpm` and macOS `pkg` packages, with apt and dnf
repositories on GitHub Pages and a container image for the server. See
[`docs/install.md`](docs/install.md) for the commands, verification and
upgrade/removal rules, and [`docs/release-runbook.md`](docs/release-runbook.md)
for the release process.

## Documentation

- [`ROADMAP.md`](ROADMAP.md): phases, numbered tasks and progress
- [`docs/install.md`](docs/install.md), [`docs/release-runbook.md`](docs/release-runbook.md): installing and releasing
- [`docs/deployment.md`](docs/deployment.md): which tiers to run, for a small team and for an enterprise fleet
- [`docs/adr/`](docs/adr/): architecture decision records (hash function, RPC framework, storage, repository model, encoding, platforms, CLI name)
- [`CLAUDE.md`](CLAUDE.md): working notes for AI coding assistants, including the Scion feature summary

## Scope

Platforms are Linux and macOS, with UTF-8 paths. Code review, code search, CI and a web UI are out of scope. graftwood only exposes the APIs they would build on. See the ADRs for the reasoning.

## License

Apache License 2.0. See [`LICENSE`](LICENSE).
