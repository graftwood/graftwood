# 0001: Hash function

Status: Accepted. Roadmap: 0.4.

## Decision
Use BLAKE3 with 32-byte output for all content addressing. This matches the existing `[u8; 32]` ID types.

Blob, tree and changeset hashes must be domain-separated, so an object of one kind can never collide with another. Use a distinct fixed prefix (or BLAKE3's key-derivation context) per kind.

## Consequences
- IDs are not git-compatible. Git ingestion (Phase 9) maps git objects to graftwood IDs rather than reusing them.
- BLAKE3 is fast and parallel, which helps hashing large blobs on the client.

## Open
ID text encoding (hex or base32) is decided in task 1.1.
