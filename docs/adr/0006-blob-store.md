# 0006: Blob store

Status: Accepted. Roadmap: 0.6 (blob part).

## Decision
Local filesystem first (task 2.3), then an S3-compatible backend (task 2.8), both behind `BlobStore`. The local backend is the dev, test and single-node default.

## Consequences
- The conformance suite (task 2.1) must pass on both.
- Per ADR 0004, blob namespaces are per repo by default.
