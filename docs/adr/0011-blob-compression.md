# 0011: Blob compression and framing

Status: Accepted. Roadmap: 1.5. Proposed while building Phase 1 and accepted when that stack was merged.

## Decision
- **A blob's ID hashes its raw content**, never its compressed form. Compression is a storage and transfer detail and can change without changing any ID.
- **zstd** (level 3) is the compression codec, through the `zstd` crate.
- **Frame format:** one codec byte (`0` raw, `1` zstd) followed by the payload. A zstd payload is a varint raw length then one zstd frame. Content under 64 bytes, or content that does not shrink, is stored raw.
- **Frames are not canonical and are never hashed.** Two encoders may produce different frames for the same blob. Integrity always comes from re-hashing the decoded content.
- **Decoding is bounded.** The declared length is checked against the 256 MiB blob limit (ADR 0010) before any work, and decompression stops one byte past the declared length. A frame that expands to a different size, or has bytes after the compressed data, is rejected. The declared length is not trusted, and neither is any size recorded inside the zstd frame.

## Why
zstd gives much better ratios than LZ4 at speeds that are fine for source and typical assets, and it is the common choice for this job. Hashing raw content keeps IDs stable across codec or version changes and makes deduplication independent of compression. Bounding decompression closes the decompression-bomb hole that a plain `decompress(data, capacity)` call leaves open when a frame records its own content size.

## Consequences
- `zstd` adds a C library (via `zstd-sys`), so builds need a C compiler. `cargo deny` still passes with the license allowlist.
- Different zstd versions may produce different compressed bytes for the same content. That is fine, and means tests must not pin compressed bytes.
- A new codec is a new codec byte, so old frames remain readable.

## Open
Compression level and the 64-byte threshold are tunable without any format change. Benchmark them in Phase 8.
