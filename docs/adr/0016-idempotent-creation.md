# 0016: Idempotent changeset creation and the client's timestamp

Status: Proposed. Roadmap: 3.3. Chosen by Claude while building Phase 3, awaiting confirmation.

## Decision
Retrying any request that creates a changeset is always safe, because a changeset's identity is its whole content.

- **The client supplies the timestamp.** It is part of the changeset's hash, and the server never reads its own clock to fill it in. A client that retries sends the same value, so the retry is the same request.
- **Creating an existing changeset is a no-op** that returns the existing one with `is_new: false`. This is also how a retry recovers from a lost acknowledgement: the first attempt committed, the reply was lost, and the second finds it.
- **A request is validated completely before anything is written**, and the one write that matters, appending to the log, is atomic. A failed request leaves no changeset behind. Blobs uploaded earlier stay and are reused.
- **Changesets the server makes itself are deterministic.** A rebased changeset keeps its author's timestamp, author and message. Merge and revert take their author, message and timestamp from the request. Repeating such a request yields the same changeset rather than a duplicate.
- The order changes are listed in does not matter.

## Why
Agents and CI jobs run at scale on unreliable networks, so retries are the normal case, not the exception. Making the identity depend on content turns "did my request take effect?" into a question the server can always answer by recreating it. Taking the time from the server would make every retry a new changeset and force an idempotency-key mechanism on top.

## Consequences
- A client with a wrong clock records a wrong time. The server does not correct it. Nothing here depends on timestamps being ordered or accurate, and ordering comes from the log and the parent links.
- Two requests that differ only in timestamp are different changesets.
- A caller must choose its timestamp once per logical operation and reuse it on every retry.

## Open
Whether the server should reject timestamps far in the future, or flag them, is a policy question for a later phase.
