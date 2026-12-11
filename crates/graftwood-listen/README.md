# graftwood-listen

The listener rules the three tiers share (`graftwood-server`, `graftwood-daemon`, `graftwood-cache`),
in one place so a change to them changes every tier together
([`docs/specs/graftwood-network-security.md`](../../docs/specs/graftwood-network-security.md)). Unix only.

## What it holds

- **`Listen`**: where a tier listens, parsed from `--listen`: a TCP address, or `unix:PATH`.
- **`bind` and `prepare`**: make a Unix socket that only its user can reach. The socket's directory must
  be a real directory (not a symlink) owned by the user and with mode `0700`
  (`check_socket_directory`), a socket another process is listening on is never replaced
  (`AlreadyRunning`), and a stale one is removed.
- **`default_socket_path`**: `$XDG_RUNTIME_DIR/graftwood/daemon.sock`, or `/tmp/graftwood-<uid>/daemon.sock`.
- **`current_user` and `is_same_user`**: the user a connection's peer runs as, from the kernel's
  `peer_cred`, checked on accept so that a directory check cannot be raced between checking and connecting.

## What it does not hold

- **TCP policy.** Refusing a non-loopback address unless `--allow-remote-clients` is each tier's
  `bind`, which knows its own flag and error.
- **TLS.** No tier terminates TLS; put a proxy in front of a tier that crosses a network.
- **Authentication.** A same-user check is not a login; callers are not identified until the hosting spec lands.

## Constraints

- No `unsafe`, as everywhere: ownership and mode come from `std::os::unix::fs::MetadataExt`, and the peer
  from tokio.
- A directory that cannot be trusted is an error naming why (`Untrusted`), never a warning, because the
  next step is binding something others could reach.
