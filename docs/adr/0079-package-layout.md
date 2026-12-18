# 0079: Package layout

Status: Accepted. Roadmap: 11.2.

## Decision

- **Four packages, one per program:** `graftwood-client` (`gw`), `graftwood-server`, `graftwood-cache` and `graftwood-daemon`. There is no metapackage; an operator installs the tiers they run. The server package carries the server's backup and maintenance units and timers.
- **Linux install layout:** binaries in `/usr/bin`; configuration in `/etc/graftwood/{server,cache,daemon}.toml` as configuration files (Debian `conffiles`, RPM `%config(noreplace)`) with environment-only secrets in `/etc/graftwood/*.env` (created by the operator, mode 0600, never packaged); mutable data in `/var/lib/graftwood/{server,cache,daemon}`; sockets in `/run/graftwood`; systemd units in `/lib/systemd/system`; documentation in `/usr/share/doc/<package>`, licence in `/usr/share/doc/<package>/LICENSE` and `/usr/share/licenses/<package>/LICENSE` where RPM expects it; man pages and shell completions in the conventional `/usr/share` paths; the agent skill in `/usr/share/graftwood/skills/gw`.
- **One system user `graftwood` (group `graftwood`)** owns the data and sockets. Packages create it on install if missing; they never delete it or its home `/var/lib/graftwood` on upgrade or removal.
- **macOS install layout:** universal binaries in `/usr/local/bin`; configuration in `/usr/local/etc/graftwood` (the payload ships `<role>.toml.default`, and the postinstall creates `<role>.toml` only when it is absent, so edits survive upgrades); data in `/usr/local/var/lib/graftwood`; sockets in `/usr/local/var/run/graftwood`; launchd plists in `/Library/LaunchDaemons/dev.graftwood.{server,cache,daemon}.plist`; documentation and licence in `/usr/local/share/doc/<package>`; the agent skill in `/usr/local/share/graftwood/skills/gw`. The system user is `_graftwood`.
- **Upgrade preserves everything mutable.** `deb`/`rpm` upgrades replace binaries and units, keep configuration, and never touch `/var/lib/graftwood`. Removal stops and disables the service, removes binaries, units and package metadata, and leaves `/var/lib/graftwood`, `/etc/graftwood` and the `graftwood` user in place. `apt purge`/`dnf remove` may remove packaged configuration files but never `/var/lib/graftwood`.
- **macOS has no uninstaller in `pkg`,** so the product installer includes a common component that installs `/usr/local/share/graftwood/uninstall.sh`; it unloads the launchd jobs and removes binaries, plists and docs, and removes configuration, data and the user only with `--purge`.

## Why

Separate packages let a cache host install only the cache, and a client host only `gw`, without dragging in a server or a database. The paths follow each platform's conventions, and the invariant that data directories survive every package operation is what makes an upgrade or a rollback safe. A fixed system user keeps file ownership stable across upgrades and across a purge that leaves data behind.

## Consequences

- Every package's maintainer scripts and nfpm/pkgbuild rules must implement the same create-user, stop-service and never-delete-data rules; install tests check them (11.19, 11.20).
- Configuration files are conffiles/config(noreplace), so local edits survive upgrades and are reported as conflicts instead.
- The server's data directory is one directory; its database and blob store are configured inside it by the default configuration.
- Package names (`graftwood-client`, ...) are the unit of repositories and upgrades.

## Open

- Whether a combined `graftwood` metapackage is worth offering later; none now.
