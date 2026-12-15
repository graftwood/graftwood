# 0029: Protocol version 2

Status: Proposed. Roadmap: 5.18. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **Version 2 adds four operations** (25 to 28) for the Phase 4 queries: path history, blame, copy detection and path search. Nothing in version 1 changes. The data types they carry (`PathHistoryPage`, `FileBlame`, `CopyRecord`, `SearchPage` and their cursors) moved from the server into `proto`, as the earlier API types did (task 3.21).
- **Negotiation is the existing hello.** The client offers every version it speaks and the server picks the highest in common, so old and new clients and servers keep working. The server refuses an operation newer than the connection's version with `BadRequest` and keeps the connection. The client library refuses to send one to an older server, with an error that says which version is needed.
- **Search patterns travel as text** and are compiled by the server, so the glob language can grow without a protocol change.

## Why
ADR 0020 said new operations come with a new version so that an old peer never sees a number it does not know. Four related operations are one version, not four.

## Consequences
- Clients that need these queries (`gw log <path>`, `gw blame`) need a version 2 server. They say so rather than failing obscurely.
