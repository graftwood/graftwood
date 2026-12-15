# graftwood

graftwood is an experimental, centralized version control system written in Rust. It is an independent implementation of the design Anthropic describes for its internal system, Scion, in [Redesigning source control](https://www.anthropic.com/research/redesigning-source-control). It is not affiliated with Anthropic. Scion's source is not public, so graftwood is built from that write-up alone.

**Status: early scaffolding.** The workspace builds and the core types and traits exist, but nothing works yet. The binaries print "not yet implemented". See [`ROADMAP.md`](ROADMAP.md) for what is done and what is next.

## The idea

Git is decentralized, but most large teams use it as a centralized system whose clients are almost all online CI jobs and agents. graftwood is built for that case:

- **Clients are always online.** They fetch on demand and keep a bounded local cache, not a full copy.
- **The server does the work.** Commits, merges and rebases happen server-side, so there is no push. History and blame are API queries.
- **Changesets, not commits.** A changeset stores the files changed relative to its first parent, plus content-addressed blob pointers. Blame, path history and the commit graph are derived data computed from changesets.
- **Immutable, content-addressed objects.** Any cache can serve a tree or blob without coordination, and there are no packfiles to maintain.
- **Sparse by design.** The working copy is optional. Sparse and virtualized checkouts are the main path.
- **Three tiers with identical RPCs:** a per-node daemon, a regional cache and the authoritative server.

## Layout

| Crate | Kind | Purpose |
|---|---|---|
| `crates/core` | lib | Objects, changesets, refs, derived-data trait |
| `crates/proto` | lib | The `ObjectService` RPC surface shared by all tiers |
| `crates/store` | lib | Storage traits for blobs, the changeset log and refs |
| `crates/server` | bin | Authoritative tier |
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
