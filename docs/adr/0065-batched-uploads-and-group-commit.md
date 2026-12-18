# 0065: Uploading many blobs, and group commit

Status: Accepted. Roadmap: D.7. Proposed while doing D.7 and accepted after review.

## Context

The comparison with git (ADR 0064) found a durable import of 10,000 files taking 61 seconds against git's 3.5. Every blob upload was a request, and every blob write ended with two syncs of the disk. On macOS, Rust's `sync_all` flushes the drive's own cache, about 3.6 ms a call; a plain `fsync` costs 0.07 ms, and a single full flush after many of them makes all of them durable. Measured on the benchmark machine: one flush per file 3.6 ms, plain `fsync` per file plus one flush for 200 files 0.19 ms a file. On Linux every `fsync` is a real flush, but several in flight at once share the filesystem's journal commit.

## Decision

- **Group commit in the blob store.** `BlobStore::put_frames` stores many frames and makes them all durable before returning. The filesystem store writes each file under a temporary name, pushes its data to the drive (`fsync`, with `rustix`; on macOS this is the plain one), renames it into place, then makes the directory entries durable and flushes the drive's cache once for the whole batch. Large batches write several files at once. A single `put_frame` uses the same path, with a batch of one, so it costs one flush where it cost two. Other backends use the default, which stores them one at a time.
- **A file that exists with the wrong length is replaced.** A crash can leave a renamed file whose data never reached the drive, after the cache flush that would have made it safe was lost. The client was never told it was stored, so it uploads it again, and the store must repair it rather than see a file and skip. A matching length is trusted, and reading verifies the hash as before.
- **Protocol version 3 adds `UploadBlobs` (operation 29):** a repository and a list of (blob id, frame), answered with the same acknowledgement as `UploadBlob` once every blob is durable. The server checks every frame before writing any, so one bad frame stores nothing; a batch is bounded in count and in bytes (`max_upload_batch_blobs` 10,000, `max_upload_batch_bytes` 64 MiB). The permission policy treats it as `UploadBlob` does (write somewhere, and a placement recorded for each blob), and the rate limiter counts its bytes. Tiers do not serve it, as they do not serve `UploadBlob`.
- **The client batches by itself.** `Client::upload_blobs` sends batches of up to 4 MiB or 1,000 blobs to a version 3 server and falls back to one at a time for an older one; `gw commit` uses it for what the server lacks.
- Per ADR 0052 a new operation is a new protocol version with a row in `docs/compatibility.md`, which a test checks against the code.

## Consequences

- A durable import of 1,000 files went from 6.4 s to 0.29 s on the benchmark machine, ahead of git's 0.45 s.
- Durability is as strong as before at the moment of acknowledgement (every blob's data and directory entry flushed). What changes is what a crash *before* the acknowledgement can leave: possibly several renamed but unflushed files, never acknowledged, which a retry repairs.
- `rustix` becomes a direct dependency of `graftwood-store` (it was already in the build through `tempfile`). It gives safe `fsync` and `F_FULLFSYNC`, so there is still no `unsafe` code in the repository.
- Group commit across *concurrent* single uploads is not done: batching is the client's job, and a client that sends blobs one at a time still pays a flush each.
