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

## Being told: webhooks and polling

CI should not poll for work. Either the server tells it, or it waits on the ref-update log:

- **Webhooks.** Configure `[[events.webhook]]` (see `docs/server.md`) and the server POSTs each matching ref update to your CI system, signed, in order and at least once. Check the signature with HMAC-SHA256 of the raw body under your secret, in constant time (`graftwood_server::webhook::verify` does it), and ignore a `X-Graftwood-Delivery` you have handled. The payload says which ref moved from what to what; follow up with `gw compare` for the details.
- **Waiting.** `RefUpdates` (`Client::ref_updates`) returns updates after a position and, with a wait, holds the request until one arrives, so a worker can follow `main` without polling and without a public endpoint.

## The merge flow, and where testing fits

Landing takes no lock and has no queue (`gw land`, `Land`): many jobs and agents can land at once, each rebased onto the head it finds, and each either lands or is told its work conflicts with what landed since. Tests therefore run after the fact:

1. **After a merge**: a webhook on `main` (or a poller) starts the test run for the new head. If it fails, `graftwood-bisect` finds the change and `graftwood-autorevert` undoes it (`docs/automation.md`).
2. **Before a deploy**: the ref a deployment follows, `release/*`, is covered by a `[[gate]]` (`docs/server.md`). Moving it asks your CI system whether the changeset has passed, and the ref stays where it is until the answer is yes.

So the throughput of `main` does not depend on the test suite, and nothing reaches a release without it.
