# 0014: S3 blob store

Status: Accepted. Roadmap: 2.8. Proposed while building Phase 2 and accepted after review.

## Decision
`S3BlobStore` stores blobs in any S3-compatible bucket (ADR 0006).

- **Sans-IO signing plus a blocking client.** `rusty-s3` builds SigV4 presigned URLs and `ureq` sends them, which matches the synchronous store API (ADR 0012) and avoids pulling in an async runtime or the large AWS SDK. TLS uses `rustls`, so there is no system OpenSSL dependency.
- **Key layout mirrors the filesystem store:** `<prefix><repo>/blobs/<ab>/<cdef...>`, with an optional configurable prefix so one bucket can hold several stores. Repositories stay separate namespaces (ADR 0004).
- **Idempotent, whole-object writes.** A `PUT` replaces an object atomically, and S3 makes a successful write visible to every later read, so there are no partial blobs and no temp files. `put` checks existence first to skip re-uploading.
- **Bounded retries.** Connection errors, `429` and `5xx` are retried up to 3 attempts with a short backoff, which is safe because every request is idempotent. Other statuses are not retried.
- **`404` is "missing", everything else is an error.** In particular `403` is an error, not "missing". S3 returns `403` for a missing key when the credentials cannot list the bucket, so deployments must grant `s3:ListBucket` along with get and put.
- **Verified reads.** Downloads are checked against the blob ID by the `BlobStore` provided methods, so a corrupted or substituted object is reported and never returned. Downloads are capped just above the blob size limit (ADR 0010).
- **Secrets stay out of logs.** `S3Config` and the store redact credentials in their `Debug` output.

## Testing
- A small in-process fake S3 server covers failure injection (retries, dropped connections, `403`, substituted objects) and runs everywhere.
- The same conformance suite runs against a real S3-compatible service when `GRAFTWOOD_TEST_S3_ENDPOINT` is set. It was verified against VersityGW, which checks request signatures and rejected the bad-credentials test as expected. A CI job runs it on every pull request, using a container image pinned by digest. MinIO would be the usual choice, but its images are no longer publicly pullable.

## Consequences
- Downloads and uploads hold a whole blob in memory (ADR 0010), so memory use scales with the largest blob.
- Presigned requests send the payload unsigned (`UNSIGNED-PAYLOAD`). Integrity comes from re-hashing on read rather than from a transport checksum.
- Multipart upload is not used. Blobs are capped at 256 MiB, under S3's 5 GiB single-`PUT` limit.

## Open
Server-side encryption, storage classes and lifecycle rules are deployment settings that this API does not expose yet. Garbage collection (task 8.4) will need object deletion.
