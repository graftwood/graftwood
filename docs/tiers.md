# Running the tiers

Graftwood's tiers answer the same object calls, so a client talks to whichever is nearest. This page is the
operator's view: what to run where, and what each tier will and will not do. The design is in
[`docs/specs/graftwood-network-tiers.md`](specs/graftwood-network-tiers.md) and
[`graftwood-network-security.md`](specs/graftwood-network-security.md).

```text
 gw ──► graftwood-daemon ──► graftwood-cache ──► graftwood-server
        one per machine       one per region      the repository
```

## The server

```sh
graftwood-server --listen 127.0.0.1:7878 --data-dir /var/lib/graftwood
```

It listens on loopback by default and **refuses any other address** unless you pass
`--allow-remote-clients` or `--tokens-file`, because on its own nothing identifies callers and it speaks no TLS. To serve
other machines, make tokens (`graftwood-server tokens create`, see the server's README), start the server with
`--tokens-file`, put a reverse proxy or load balancer that terminates TLS in front of it, and give `gw` and the daemon the
`https://` address. Each person or agent runs `gw login` with its own token; the daemon passes the credential of the
client it serves on to the server and holds none, so jobs with tokens of different rights must not share a daemon. A
cache takes a read-only token with `--upstream-token-file` and serves its clients without one: run it where only your
clients can reach it. It sheds load past `--max-in-flight` (256) requests, queueing `--max-queued` (64) and
answering the rest `Unavailable`; `/healthz` and `/v1/version` are never shed. `--listen` may be repeated and may
be `unix:PATH` for a socket only its user can reach.

## The daemon (one per machine)

```sh
graftwood-daemon --upstream https://graftwood.example --store ~/.cache/graftwood
```

It listens on a private Unix socket, keeps a bounded node-local object store, and fetches each object from its
upstream once however many working copies ask. `gw` finds it by itself when its upstream is the server `gw` is
talking to. Every client of a daemon can read every object in its store, so **a daemon belongs to one user**: jobs
of different trust run as different users, or with `gw --no-daemon`.

## The cache (one per region)

```sh
graftwood-cache --upstream https://graftwood.example --listen 127.0.0.1:7879 --max-bytes 8589934592
graftwood-daemon --upstream https://graftwood.example --cache http://cache.internal:7879
```

The cache answers `POST /v1/objects` from memory and nothing else (every other route is `404`), so a daemon
sends it only object reads and sends everything else (refs, writes, history) to the server. It checks every
object against its id before it keeps or returns it, so a compromised cache cannot serve forged content; a restart
empties it and costs refetching, never correctness. A cache that is down fails the read: a daemon never falls back
to asking the server for objects, so a cache outage is visible and does not become a stampede on the server.

## Certificates

`gw` and the daemon verify an `https://` server against the built-in roots, or against a PEM file you name with
`--ca-file` (or `GRAFTWOOD_CA_FILE`), which replaces them so a private server cannot be impersonated by a public
authority. There is **no option to skip verification**. A plain `http://` URL to a host that is not this machine is
refused unless `--allow-insecure-http`.

## Which server

`gw remote` prints the server a command would use. It is, in order: `--server`, `GRAFTWOOD_SERVER`, the working
copy's remote (`.gw/config`), your own (`gw remote set --user URL`), then `http://127.0.0.1:7878`. A working
copy's config is untrusted input, since it can arrive in an archive: before `gw` sends anything to a remote that
differs from the one a working copy was made from, it asks that server whether the working copy's base changeset
exists, and stops with `WrongRepository` if not, with nothing sent but the question. A URL with a user name or
password is refused.

## What to watch

| Symptom | Likely cause |
| --- | --- |
| `Unavailable` with `processed: false` | a tier shed the request before running it; retry with backoff (reads and refused writes are retried by `gw`) |
| `Unavailable` with no `processed` | a tier's upstream is unreachable; a write is not repeated blindly |
| `InsecureUrl` | an `http://` address off this machine; use `https://` |
| `BadCaFile` | `--ca-file` names a missing file or one with no certificate |
| `WrongRepository` | the working copy's remote does not hold its history |
