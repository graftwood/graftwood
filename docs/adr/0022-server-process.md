# 0022: The server process

Status: Proposed. Roadmap: 3.20. Chosen by Claude while building Phase 3, awaiting confirmation.

## Decision
- **One binary, three commands:** `serve` (default), `health` and `check-config`. Arguments are parsed by hand, since there are two options and three words.
- **TOML file for settings, environment for secrets.** The file can be kept in version control and shown in bug reports. Secrets (token, S3 keys) are read only from the environment, and a few variables override file settings so a container needs no file. Unknown keys are errors.
- **Validate everything before opening anything.** A mistake is one clear message and exit code 2. Runtime failures exit 1.
- **Refuse to be accidentally exposed.** A non-loopback TCP address needs both TLS and a token, or `allow_insecure = true`.
- **SQLite for metadata, filesystem or S3 for blobs**, as decided in ADRs 0003, 0006, 0013 and 0014. The blob store is chosen at runtime behind `Arc<dyn BlobStore>`.
- **A small HTTP health endpoint** (`GET /healthz`) that checks the metadata store, reports 503 while shutting down, and is also what the `health` subcommand and a container health check use. It is separate from the RPC listener so it needs no protocol, credentials or TLS.
- **Logging with `tracing`:** text or JSON to stderr, filtered by `RUST_LOG`-style directives from configuration. Secrets are never logged.
- **Graceful shutdown on SIGTERM or SIGINT**, as described in ADR 0021, with the health endpoint turning unhealthy first so orchestrators stop sending work.
- **Concurrency is set by `max_blocking_threads`,** because every request runs on the blocking pool (ADR 0021).

## Why
The process is the only piece that makes the server usable by anyone, so its failure modes (bad config, busy port, corrupt database, kill -9, restarts) matter as much as its features, and each has a test that runs the real binary. Keeping secrets out of the file and the log is cheap now and expensive to retrofit.

## Consequences
- Configuration reload without restart is not supported.
- The health check proves the metadata store answers, not that blob storage does. A deeper check would cost S3 requests on every probe.
- Metrics, tracing export and per-repository settings are later work.
