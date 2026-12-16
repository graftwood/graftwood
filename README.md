# graftwood

graftwood is an experimental, centralized version control system written in Rust. It is an independent implementation of the design Anthropic describes for its internal system, Scion, in [Redesigning source control](https://www.anthropic.com/research/redesigning-source-control). It is not affiliated with Anthropic. Scion's source is not public, so graftwood is built from that write-up alone.

**Status: early.** The data model, storage layer and server (including a runnable `graftwood-server` and a client library) work and are tested. `gw` can check out (fully or sparsely), edit, commit, land, update with conflict handling, and answer history and blame questions, and ships an agent skill. The cache and daemon tiers are not built yet, and the server has no real access control yet (a shared token only). See [`ROADMAP.md`](ROADMAP.md) for what is done and what is next.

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

## Documentation

- [`ROADMAP.md`](ROADMAP.md): phases, numbered tasks and progress
- [`docs/adr/`](docs/adr/): architecture decision records (hash function, RPC framework, storage, repository model, encoding, platforms, CLI name)
- [`CLAUDE.md`](CLAUDE.md): working notes for AI coding assistants, including the Scion feature summary

## Scope

Platforms are Linux and macOS, with UTF-8 paths. Code review, code search, CI and a web UI are out of scope. graftwood only exposes the APIs they would build on. See the ADRs for the reasoning.

## License

Apache License 2.0. See [`LICENSE`](LICENSE).
