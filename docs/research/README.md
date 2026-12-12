# Research

Source material the design draws on. It is background, not requirements: what Graftwood must do is in
[`../specs/`](../specs/README.md).

## In this repository

- [`openai-pando.md`](openai-pando.md) — notes on how another large-scale system approaches the same problem, written for the
  scale-hardening work.

## Outside, and where to read it

- **The design Graftwood follows.** Anthropic's engineering post
  [*Redesigning source control*](https://www.anthropic.com/engineering/redesigning-source-control) describes the system the
  architecture is modelled on: server-side history and merging, changesets that list only what changed, content-addressed
  objects, and clients that fetch only what they name. The architecture spec says where Graftwood follows it and where it
  adapts it to open-source building blocks.
- **How git stores and moves data.** The Pro Git book's chapter on git internals
  ([git-scm.com/book/en/v2/Git-Internals-Plumbing-and-Porcelain](https://git-scm.com/book/en/v2/Git-Internals-Plumbing-and-Porcelain)),
  and git's own format and protocol documents (`gitformat-pack`, `gitprotocol-v2`, `git-fast-import`) in its repository, which
  `gw git import` and `gw git export` rely on.
- **Why the design differs from git's.** The architecture spec's problem statement is the short version: git assumes every client
  is offline and keeps a full history, and thousands of short-lived, always-online clients that each want a small slice of a large
  tree pay for the whole repository.
