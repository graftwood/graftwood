# 0003: Metadata store

Status: Accepted. Roadmap: 0.6 (metadata part).

## Decision
SQLite first, then Postgres. Both sit behind the `ChangesetLog` and `RefStore` traits, plus the derived-data tables (task 2.6). SQLite is the dev, test and single-node backend. Postgres is for a real multi-node deployment.

## Consequences
- Ref moves are compare-and-swap on one row in both backends.
- The conformance suite (task 2.1) must pass on both, which keeps trait semantics honest.
- Neither backend matches Spanner's horizontal scale. Scale-out beyond one Postgres is a later decision.

## Open
Blob store: local filesystem first, then S3-compatible (tasks 2.3, 2.8). Not yet recorded as a decision.
