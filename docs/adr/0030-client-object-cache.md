# 0030: The client's local object cache

Status: Proposed. Roadmap: 5.1. Chosen by Claude while building Phase 5, awaiting confirmation.

## Decision
- **Objects as files, bounded, least recently used out.** Trees and blobs are kept as files under a directory (`blobs/ab/<hex>`, `trees/ab/<hex>`), up to a configured total size. Over the bound, the least recently used are removed. An object larger than a quarter of the bound is valid but not kept, so one huge file cannot flush everything else.
- **Never trust what is read back.** Blobs are stored as their storage frames and opened against their ID, trees are decoded and re-hashed. A file that fails is removed and counted as a miss.
- **Safe to share between processes.** Writes go to a temporary file and are renamed into place. A file another process removed is a miss. Recency is the file's modification time, which every process sees, and a file not in a process's index is picked up when asked for.
- **No fsync.** The cache is a copy of data that can be fetched again, and everything read is verified, so losing a file in a crash costs a fetch and never correctness.

## Why
Content addressing means a cache never needs invalidating, only bounding. Verifying on every read means a corrupt disk or a bug in an earlier version cannot turn into wrong content in a working copy.

## Consequences
- Each process keeps its own size accounting and re-reads the directory on open, so several processes can briefly exceed the bound together. Each trims itself on its next write.
- Recency from modification times has the resolution of the file system.
