# Asking the server from CI

A CI job, a bisect script or an agent does not need a repository to ask what a change did. Everything below is answered by the server from its own data, so the job holds only the answer.

## With `gw`

Set `GW_SERVER`, `GW_REPO` and `GW_TOKEN`, add `--json`, and run in any directory. Revisions are ref names (`main`) or full changeset IDs, so a change that has not landed is named by its ID.

| Question | Command | Answer |
|---|---|---|
| What did this change do, apart from what `main` did since? | `gw --json compare main CHANGE [--patch]` | `merge_base`, and `files` with `path`, `status` (`added`, `modified`, `deleted`), the old and new blob IDs and, with `--patch`, a unified `diff` |
| Where did it branch from `main`? | `gw --json merge-base main CHANGE` | `bases` |
| Is this commit already in that history? | `gw --json is-ancestor A B` | `is_ancestor` |
| What happened to this file (or directory)? | `gw --json log PATH --rev REV` | `entries`, newest first |
| Who wrote each line? | `gw --json blame PATH --rev REV` | `lines` with `origin` and `author` |
| Which files match? | `gw --json search 'src/**/*.rs' --rev REV` | `files`, and `more` if the limit cut it short |
| Where is main? | `gw --json refs` | `refs` |

`compare` reports the changes HEAD made since it branched from BASE, not the difference between the two tips, so work that landed on `main` meanwhile does not show up as a change HEAD made. Reads go through the node's daemon and the regional cache when they are configured; the questions themselves are the server's. The shapes are in `gw schema`.

## Over the protocol

`gw` is a thin client over the operations in `docs/wire.md`, and so is any other program: `DiffAgainstMergeBase`, `MergeBases`, `IsAncestor`, `IsLanded`, `History`, `PathHistory`, `Blame`, `CopiesIn`, `SearchPaths` and `ListUnlanded` need no files on the caller's side. In Rust, `graftwood_client::Client` has a typed method for each (`diff_against_merge_base`, `merge_bases`, `history`, ...). Where permissions are in force (ADR 0048) the answers leave out what the caller may not read.
