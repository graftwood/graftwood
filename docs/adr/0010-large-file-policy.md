# 0010: Large files and binary content

Status: Accepted. Roadmap: 1.6. Proposed while building Phase 1 and accepted when that stack was merged.

## Decision
- **Opaque bytes.** A blob is exactly the bytes of the file. There is no text/binary distinction in the data model, and nothing converts line endings, checks encodings or sniffs content. Any file round-trips unchanged.
- **No chunking in format version 1.** Each file is one blob, held whole in memory.
- **Hard limit of 256 MiB per blob** (`MAX_BLOB_SIZE`, 268,435,456 bytes). The format never accepts more. A deployment may configure a lower limit, never a higher one.
- Limits are checked from a declared length before anything is read or allocated.

## Why
Chunking (content-defined or fixed) is a large design area: it changes IDs, deduplication, the fetch protocol and partial reads. None of that is needed to build a working system, and adding it later is possible as a new format version. A fixed whole-blob model keeps hashing, storage, caching and integrity checks simple. 256 MiB comfortably covers source files and typical binary assets while bounding per-request memory on servers and caches.

## Consequences
- Files over the limit cannot be stored. Teams that need them must keep them outside the repository.
- Blob APIs take and return whole `Vec<u8>` for now. Streaming reads and writes can be added later without changing IDs.
- If chunking is added, it is a new format version with its own ADR. Existing blob IDs stay valid.

## Open
The right limit for a real deployment is unknown. 256 MiB is a starting point to revisit once there is benchmark data (roadmap 8.9).
