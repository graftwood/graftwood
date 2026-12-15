# 0004: Repository model

Status: Accepted. Roadmap: 0.7.

## Decision
One service hosts multiple repositories. Every key, RPC and storage row carries a repo ID from the start. A single monorepo is just one repo in the service.

## Consequences
- Slightly more plumbing up front (`RepoId` in `core`, passed through the store traits and `ObjectService`) in exchange for no later retrofit.
- Content-addressed blobs could be shared across repos, but permission checks make that unsafe by default. Default to per-repo blob namespaces and revisit as an optimization.
- Caches and the daemon key objects by (repo, ID), which interacts with task 7.3.
