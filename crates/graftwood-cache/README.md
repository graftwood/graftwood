# graftwood-cache

A regional, read-through cache of immutable Graftwood objects, for the network tier between
daemons and the server ([`docs/specs/graftwood-network-tiers.md`](../../docs/specs/graftwood-network-tiers.md)).

```sh
graftwood-cache --upstream https://graftwood.example --listen 127.0.0.1:7879
graftwood-daemon --upstream https://graftwood.example --cache http://127.0.0.1:7879
```

It answers `POST /v1/objects` from memory, fetches what it lacks from its upstream (always the
server) in one request, checks every object against its id before it keeps or returns it, and
shares one fetch among concurrent requests for the same object. Every other route is a `404`: it
holds no refs, no log, and no derived data, and is never sent a credential that can write. It is
bounded (`--max-bytes`, `--upstream-concurrency`, `--upstream-queue`; a request that finds the
queue full is answered `Unavailable`) and disposable: a restart empties it and costs refetching,
never correctness.

`--listen` takes a TCP address or `unix:PATH` and may be given more than once. A non-loopback TCP
address is refused unless `--allow-remote-clients`, since nothing identifies callers and the cache
speaks no TLS (terminate it in front, as for the server). `--ca-file` and `--allow-insecure-http`
govern the upstream connection, as for `gw`.
