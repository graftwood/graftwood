# Background: OpenAI's Pando

OpenAI described how it scaled Git for its monorepo in
[*Scaling Git at OpenAI*](https://openai.com/index/scaling-git-at-openai/)
(November 2026). This note is a secondhand summary: it was written from a
fetched copy of the article, not from the system, so check a figure against the
article before quoting it. Pando keeps Git as the client and the protocol, which
Graftwood does not, so the useful parts are the server-side ideas.

## The problem they report

Codex multiplied parallel work: several changes in CI at once per engineer, each
push triggering jobs that fetch the same commit, and more clones from dev
environments and research jobs. From late 2025 the systems serving the monorepo
had slow fetches and pushes and failed merges, and reliability at times fell
below 90%. They asked whether they had hit a limit of Git or of how they served
it, and concluded the second.

## Alternatives they rejected

- **Three-phase commit across full replicas.** Every replica holds the repository,
  a majority must accept each ref update, and refs update one at a time. Disk and
  network latency sit on the push path and saturate under load.
- **A shared write-ahead log in blob storage.** Packs upload in parallel, then an
  entry is appended to one manifest by compare-and-swap. Pushes to unrelated
  branches contend on the manifest, and more blob capacity does not help.

## What Pando does

- **Two assumptions dropped.** No repository-wide point-in-time view of all refs,
  and no unique packfile per client.
- **Causal consistency per ref.** A push stores its pack as an immutable blob and
  records a ref version: the new tip, the pack, and the earlier ref versions it
  depends on. Serializability holds per ref, so clients conflict only when they
  push the same ref at the same time. Two readers of one clone may see two refs
  at different versions.
- **Advertise little.** Only a designated trunk branch is advertised by default,
  since a full ref advertisement can exceed 100 MiB with millions of branches.
  The cost is that a push to a side branch resends what is outside trunk. They
  report a median resulting pack under 20 KiB and a 99th percentile under 3 MiB.
- **Constant metadata cost per push.** The synchronous part writes the ref version
  and pointer, so the commit is fetchable at once. Follow-up work, such as
  compaction, is recorded in the same transaction and done later. The only
  contended key is the ref pointer.
- **Streaming validation.** The incoming pack is checked in one streaming decode
  while it is written to blob storage, never unpacked into a local repository.
- **Fetch planning.** A fetch maps what the client has and wants to ref versions
  and picks stored packs: O(1) metadata work per push, O(log Δ) per fetch, where Δ
  is the distance in ref versions between the client and the tip.
- **Compaction.** Each push makes a small pack. Background workers merge them into
  covers spanning ranges of ref versions, growing geometrically like an LSM tree,
  up to level four in their monorepo. Covers are kept and not garbage collected,
  and act as a skip list.
- **Bytes bypass the server.** The server replies with an empty inline pack and
  URIs, so clients download from regional caches. A blob-store cache is routed by
  consistent hashing, with a separate cache for metadata. They report cache hit
  rates above 99%, nearly a petabyte a day, and one hour with over 57 TB served,
  mostly from local disk, on a handful of CPU cores.

## How they built and rolled it out

Rust, designed by one engineer and implemented by agent teams, in about ten weeks
to production. A conformance suite compared behavior with real Git. Deterministic
simulation testing found races in negotiation and pack planning, and Lean and
TLA+ models checked invariants. A read- and write-through proxy in front of the
old system kept both in sync with no downtime and warmed Pando's caches while
hundreds of integrations moved over.

## What this means for Graftwood

- **The core choices are confirmed.** An append-only log, a compare-and-swap on one
  ref record, immutable content-addressed objects, and no cross-record
  transaction are the same conclusions Pando reaches by another road.
- **Compaction is not needed.** It exists to keep a client from fetching tens of
  thousands of packs to catch up. A Graftwood client fetches the changed subtrees
  of one root tree, and history queries already use first-parent skip lists, so
  the cost is already logarithmic in distance.
- **Ref listing must be bounded.** `ListRefs` is specified without a limit.
- **Readers must not assume a joint snapshot of two refs.** Our refs are
  independently versioned, and the API says nothing about reading two.
- **Testing and measuring.** Deterministic simulation of the ref compare-and-swap
  and the tiers, and a benchmark that reports the spread of a change's size, not
  only wall-clock medians.
- **Later, not now.** Sending bulk object reads straight from an object store, and
  spreading objects across several caches by consistent hash, matter once there
  is more than one cache or an S3 object store.

The matching design is in
[`../specs/graftwood-scale-hardening.md`](../specs/graftwood-scale-hardening.md).
