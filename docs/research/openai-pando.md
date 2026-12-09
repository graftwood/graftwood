# Background: OpenAI's Pando

OpenAI described how it scaled Git for its monorepo in
[*Scaling Git at OpenAI*](https://openai.com/index/scaling-git-at-openai/)
(Aaron Friel, Taylor Blau, and Ted Nyman, 2 November 2026). Pando keeps Git as the
client and the protocol, which Graftwood does not, so the useful parts are the
server-side ideas.

## Provenance and limits

This note is secondhand. It was written from a subagent's section-by-section
reading of a fetched, model-extracted rendering of the page (44,693 characters,
complete from the introduction to "What's next", with no truncation reported), not
from the raw HTML. Treat it accordingly:

- Wording is paraphrased. Quote the article, not this note.
- The seven diagrams are known from their captions and alt text, not their
  pixels. The simulation widget's results are not in the text at all.
- The article says the simulation consists of "synthetic teaching models, not
  production benchmarks". Only the production figures below are measurements.
- Figures with a unit are as the article states them. Dates it gives as "this
  year" or "last year" are resolved from its publication date.

## The article, section by section

### Introduction

Monorepo demand grew sharply, and source control had to scale to the concurrency
Codex enables. Pando is a new backend for Git repositories, built without
interrupting work or changing how Git is used, and it now serves all development
in OpenAI's monorepo. Two goals: writes that scale horizontally, tuned for
concurrent pushes to many branches, and read throughput high enough that a client
saturates its network. Median push latency fell by nearly 5x (the deployment
section says nearly 80%, the same improvement), and Pando delivers nearly a
petabyte of Git data a day.

### Why a new system

- Codex multiplied parallel work: more branches, pushes, merges, and fetches and
  clones from dev environments, research jobs, and CI.
- Demand compounds. An engineer may have several changes in CI at once, and each
  push can start several jobs that fetch the same commit.
- From about the end of 2025 the monorepo systems struggled: slow fetches and
  pushes, failed merges, and reliability at times below 90%.
- They asked whether this was a limit of Git or of how they served it, and kept Git
  because its workflow is widely adopted and client improvements can be upstreamed.
  Their fork is at `github.com/openai/git`.

**Engineering for Git at scale.** Two dimensions: many writers on different
branches, and many readers of the same history. For writes, each branch's updates
are coordinated on their own, so unrelated branches proceed in parallel, at the
price that a reader of several branches may see them at different points in time.
For reads, packfiles are reused across fetches instead of generated per client. A
client may download objects it already has, and in return the server sends the same
bytes to many clients with little computation.

**Git object storage primer.** Objects (blob, tree, commit, tag) are immutable and
identified by a hash of type and content, so unchanged files reuse objects. Refs
point at commits. Loose objects are a file each; packfiles store objects as deltas
and are located through an index. A fetch sends wants and haves, and the server
sends the objects reachable from the wants and not the haves. A push uses the
advertised refs to avoid sending what the server knows, so a pack can depend on
existing objects and cannot rebuild history alone. A replica must be able to supply
every object reachable from a new ref value before it serves that value, and a
single global write order makes unrelated pushes wait on each other.

### Conventional distributed designs they evaluated

**Three-phase commit.** Each replica holds the whole repository and the incoming
pack is copied to all of them in parallel. A coordinator gets a majority to accept
the ref update: each replica locks its ref and checks the expected old commit, then
gets pre-commit and commit. Any up-to-date replica can advertise the new tip, and
reads are local and consistent. Costs: refs update one at a time, a push needs
several round trips, and replica disk performance and latency sit on the push path.

**Write-ahead log.** A shared manifest in blob storage orders updates. The server
uploads the pack, prepares the ref update, and appends an entry to the manifest by
compare-and-swap; on a conflict it reads the intervening entries, rechecks, and
retries with the pack already uploaded. Packs upload in parallel, but every push,
even to unrelated branches, contends on the manifest. The CAS round trip limits the
publish rate, a faster blob store helps, and batching trades latency for
throughput. More blob capacity does not fix the contention, and replicas must read
and index packs before serving them, so a replica that falls behind slows fetches.

### Architecting Pando

**Rethinking constraints.** Two assumed requirements were dropped: point-in-time
consistency across all refs of a repository, and a unique packfile per client. In
their place: causal consistency for writes and packfile reuse for reads.

**Causal consistency.**
- A push stores its pack as an immutable blob. Each branch move records a ref
  version in the metadata store: the new tip, the pack that supplied it, and the
  earlier ref versions the pack depends on. Both stores scale horizontally.
- A fetch replays a set of ref versions, meaning packs, to rebuild the writer's
  state. Each ref is serializable, and clients conflict only when they push the
  same ref at the same time.
- Trunk pushes add incremental packs. A side-branch push re-includes the topic's
  earlier commits, so a reader who has the advertised trunk can fetch the topic in
  one pack.
- Consequence: no point-in-time view across refs. During a full clone one client
  may see `foo` at v1 and `bar` at v2 while another sees the reverse. Users depend
  on the order of updates to one ref.

**Comparing approaches (simulation).** 1,000 clients, each on a distinct branch,
each repeatedly pushing unique commits, over three infrastructure tiers; 3PC is
modelled with repository-wide consistency relaxed. The widget measures total
duration and push-to-fetch latency: the time from the first attempt, retries
included, until an independent reader verifies the commit, including waiting for a
reader slot and excluding builds and tests. Its narrative: 3PC's write latency
grows under load as disks saturate, the WAL's read latency grows as servers
struggle to read the journal, and Pando sustains many thousands of clients. The
widget calls itself a teaching model.

**Scaling pushes.**
- A conventional server advertises every branch. Pando advertises a select set. A
  full advertisement across millions of branches can exceed 100 MiB, and a
  consistent view of all refs needs coordination or queries that scale with the
  number of refs.
- A pack built against a subset depends only on what the server lets the client
  exclude, so the server can reuse it for later fetches. More advertised refs give
  smaller pushes and packs that are harder to reuse; none give full-history packs
  anyone can reuse and make every fetch a full clone. Most of the size reduction
  comes from advertising one ref.
- The default advertises only the designated trunk, so advertisement size stays
  constant as branches grow. Repeated pushes to one branch, and stacked branches,
  resend what is outside trunk: the median pack on that path in the monorepo is
  under 20 KiB, the 99th percentile under 3 MiB.
- A metadata update has a synchronous part, the ref version and pointer, so the
  commit is fetchable at once, and an asynchronous part such as scheduled
  compaction, recorded in the same transaction. A very large push writes only some
  of its commits synchronously. Metadata cost per push is constant in its size.
- Only the ref pointer is contended, guarded by compare-and-swap. Throughput scales
  by adding servers, metadata-store units, or blob stores.
- A push is validated in one streaming decode while written to blob storage, never
  unpacked into a local repository. A multi-key transaction records the ref version
  and updates the pointer atomically, which gives read-your-own-write consistency.
  The cost is O(1) metadata reads and writes.

**Line-rate fetch and clone.**
- Conventional servers compute set differences from haves and wants, compress, and
  send, which is costly and resists caching. Pando maps haves and wants to ref
  versions through commit mappings recorded at push time, and selects the stored
  packs that cover the difference. A side branch brings its trunk dependencies.
- It uses the `packfile-uri` feature exclusively: an empty inline pack, then URIs
  for the real ones, because the protocol allows one pack per HTTP response.
  OpenAI contributed improvements upstream.
- Regional clusters have an "Express" cache in front of the blob store and a
  separate service caching the metadata store, so a request can be served wholly
  from cache. Consistent hashing routes pack requests to Express servers. Hit rate
  is over 99%, and ordinary cloud VMs saturate 10 Gbps links.
- A fetch costs O(log Δ) metadata reads, Δ being the shortest distance in ref
  versions between what the client has and what it wants.

**Compaction and time to first byte.** Conventional servers repack and collect
garbage, which is heavy on compute and I/O. A client could otherwise need tens of
thousands of packs a day to catch up on trunk, and one URI per push is infeasible.
Each push makes an L0 pack, the smallest transmittable unit. Background workers
gather packs into covers over ranges of ref versions, growing geometrically per
level as in an LSM tree, up to L4 in the monorepo. A full cover is compacted into
one pack, which compresses better and acts as a skip list over ref versions, so
planning is logarithmic in how far behind the client is. Packs at every level are
kept and not collected, and one object read from L0 touches less data than from L4.

### Building Pando

Built with Codex in 10 weeks from kick-off to production, with traffic since April
2026: one engineer designed it, agent teams implemented it, and a handful of
engineers deployed it. Greenfield Rust with no legacy dependencies. A conformance
suite tests changes against standard Git. Deterministic simulation testing checks
invariants and found races and regressions in negotiation and pack planning.
Agents wrote Lean and TLA+ to formalize a "theory of Pando", used to find bugs and
prove properties, and run sessions for hundreds of hours on edge cases. Agents
red-team Git and Pando around the clock. The article names the models involved;
that detail is omitted here as not useful.

### Deploying Pando

- A read- and write-through proxy in front of the existing system kept both in
  sync and moved traffic with no downtime. Pando deduplicated and combined requests
  before proxying, so legacy tools stayed healthy, and pushes through it warmed
  Pando's cache and improved the old backend's reliability.
- Clients got OpenAI's public Git build, on developer machines and in the ChatGPT
  desktop app, migrated in phases through an internal Git CLI wrapper. Hundreds of
  integrations using legacy APIs, webhooks, and repository downloads moved too.
  Codex skills prepared checkouts and guided agents through migration.
- Results: better merge reliability (no figure), median push latency down nearly
  80%, nearly a petabyte a day on a handful of CPU cores, and over 57 TB of packs
  in one hour with over 99% of bytes from local disk cache.

### Contributing back to Git

Serving reusable packs made downloading and indexing them central. They fixed edge
cases in concurrent downloads, cleanup after interruption, and resuming completed
downloads, added validation when accepting an existing pack for a fetch, added
tracing for `packfile-uri` downloads and byte counts for pack generation, and made
their Git build download and index independent packs in parallel. "Explicit
haves" lets a server advertise a branch's tip apart from history a pushing client
may omit, so `--force-with-lease` can check against trunk alone and the pack can be
built against trunk and reused. Some changes are upstream, the rest in their fork.

### What's next

More parallelism, merge reliability, and publishing speed without workflow change;
many agents collaborating on one repository; possibly sharing the technology
outside OpenAI; continued upstream work.

## Pando and Graftwood side by side

| Question | Pando | Graftwood |
| --- | --- | --- |
| Client and protocol | Git, unchanged | Our own, no packfiles |
| Unit of write | An immutable pack per push | A changeset appended to a log, objects by id |
| What is contended | One ref pointer, by compare-and-swap | One ref record, by compare-and-swap |
| Cross-ref consistency | None; causal per ref | None stated, to be stated by the spec in this phase |
| Push cost | O(1) metadata, constant in size | Proportional to the change; not measured yet |
| Validation | One streaming pass into blob storage | Hash check of each object on the way in |
| Read path | Select stored packs; compact them for log-distance planning | Fetch the changed subtrees of one root tree; skip lists for history |
| Why compaction | To avoid thousands of packs to catch up | No packs, so nothing to compact |
| Ref advertisement | Trunk only, since refs can number millions | `ListRefs` unbounded today |
| Caches | Blob-store cache and a metadata cache, hashed across servers | One object-only cache, memory, no metadata |
| Bytes path | `packfile-uri` to a cache or blob store | Through the server or cache |
| Testing | Conformance suite, deterministic simulation, Lean and TLA+ | Example-based tests, crash faults |
| Rollout | Read- and write-through proxy, no downtime | Git import and export |

## What this means for Graftwood

- **The core choices are confirmed.** An append-only log, a compare-and-swap on
  one record, immutable content-addressed objects, and no cross-record transaction
  are the conclusions Pando reaches from a harder starting point.
- **Compaction is not needed.** It exists because Git's unit of transfer is a pack
  per push. Ours is a tree diff by id.
- **Ref listing must be bounded, and cross-ref reads must be stated as
  independent.** Pando makes both points outright.
- **Measure and explore.** Deterministic simulation of the ref compare-and-swap and
  the tiers, and a benchmark that reports the spread of a change's size rather than
  only medians.
- **Caching immutable metadata is a question.** Pando caches its metadata store;
  our rule is that the log, refs, and derived data never reach a cache. A
  changeset and its derived data are immutable by id, so a cache could hold them
  without invalidation. Refs and the log's tail could not. See the spec's open
  questions.
- **Later, not now.** Sending bulk object reads straight from an object store, and
  spreading objects across several caches by consistent hash, matter once there is
  more than one cache or an S3 object store.

The matching design is in
[`../specs/graftwood-scale-hardening.md`](../specs/graftwood-scale-hardening.md).
