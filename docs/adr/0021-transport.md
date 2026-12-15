# 0021: Transport, TLS and the client library

Status: Proposed. Roadmap: 3.19. Chosen by Claude while building Phase 3, awaiting confirmation.

## Decision
- **tokio for the server's connections, blocking I/O for the client.** The server accepts on TCP and unix sockets and runs each request on the blocking pool, because the server library and its stores are synchronous (ADR 0012). The client (`graftwood-client`) is plain blocking `std` I/O, so the CLI needs no runtime.
- **TLS is rustls with the `ring` provider**, for TCP only. Certificates and keys are PEM files. Unix sockets are plain: they are created owner-only (mode 0600) and are for local use. TLS 1.2 and 1.3 are offered, and no client certificates are required, since clients authenticate with the hello's credentials.
- **The `ring` provider is deprecated in rustls** because it has no post-quantum key exchange. The alternative, `aws-lc-rs`, needs a C toolchain on every platform we build and package for (Phase 11). We take `ring` and allow the deprecation in one place, `net/tls.rs`, and in the client. Revisit when packaging is settled.
- **Every connection is bounded:** a frame size limit (default 257 MiB), a handshake timeout, an idle timeout, a stall timeout for reads that stop mid-frame, and a cap on connections. A connection over the cap gets an `Unavailable` rejection and is closed (over TLS it is just closed, since answering would cost a handshake).
- **Authentication is a hook.** `Authenticator` receives the hello's opaque credentials. `AllowAll` and a constant-time `StaticToken` ship now. Real identities and per-directory permissions are tasks 7.1 and 7.2.
- **Graceful shutdown:** stop accepting, let requests already running finish and be answered, close idle connections, and wait up to a grace period. Unix socket files are removed.
- **The client verifies what it fetches.** `get_blob` opens the storage frame and checks it against the ID asked for.

## Why
Keeping the server library synchronous and putting the network around it keeps the tested core unchanged. The blocking pool bounds concurrent work, and a long poll (`RefUpdates` with a wait) occupies one pool thread, so the pool size is the real concurrency limit for those. If subscriptions become common, an async notification path is the next step.

## Consequences
- The connection cap and the blocking pool (default 512 threads) are independent limits. The server process sets the pool size from its configuration (ADR 0022).
- TLS 1.2 is allowed for older clients. It can be dropped by configuration later without a protocol change.
