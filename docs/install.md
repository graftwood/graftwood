# Installing Graftwood

Graftwood ships three programs: `gw`, the client; `graftwood-server`, which serves a
repository; and `graftwood-daemon`, a per-machine cache and file watcher that sits
between `gw` and a server. Every release on the
[releases page](https://github.com/graftwood/graftwood/releases) has packages for
Linux (amd64 and arm64) and macOS (Apple silicon), with `SHA256SUMS` and a build
attestation for each file. In the commands below, `VERSION` is a release's version,
such as `0.3.0`, without the `v`.

If you have a Rust toolchain, `cargo install --git https://github.com/graftwood/graftwood
graftwood` builds only `gw`; the packages are how you get the server and the daemon
without building them. Nothing is published to crates.io yet.

## Which package

| You have | Download |
| --- | --- |
| Debian, Ubuntu, or anything that reads `.deb` | `graftwood_VERSION-1_amd64.deb` (or `arm64`), and `graftwood-server_VERSION-1_amd64.deb` for a server |
| Fedora, RHEL, openSUSE, or anything that reads `.rpm` | `graftwood-VERSION-1.x86_64.rpm` (or `aarch64`), and `graftwood-server-VERSION-1.x86_64.rpm` for a server |
| Another Linux, or you want no package manager | `graftwood-VERSION-x86_64-unknown-linux-gnu.tar.gz` (or `aarch64`) |
| Alpine, a container with nothing in it, or a Linux older than glibc 2.35 | `graftwood-VERSION-x86_64-unknown-linux-musl.tar.gz` (or `aarch64`), which is static |
| A Mac with Apple silicon | `graftwood-VERSION-aarch64-apple-darwin.dmg`, or the `.tar.gz` |
| Windows | the Linux package, inside WSL; see [Windows](#windows) |

The `graftwood` package holds `gw` and `graftwood-daemon`; `graftwood-server` holds the
server, so a laptop does not get one. Neither package starts anything or opens a port.
The glibc builds are made on Ubuntu 22.04 and need glibc 2.35 or later.

The static build runs anywhere, but musl's memory allocator is slower than glibc's and
the server allocates a good deal. Each release carries `benchmarks-VERSION.txt`, which
measures the two on the same machine; read it before choosing the static server for a
busy repository, and prefer the glibc build there if the numbers matter to you.

Packagers: [`distribution.md`](distribution.md) renders a Homebrew formula and an Arch
`PKGBUILD` from a release's checksums and says how to publish them and apt and yum repositories.

## Check what you downloaded

```sh
sha256sum -c SHA256SUMS --ignore-missing          # on macOS: shasum -a 256 -c SHA256SUMS --ignore-missing
gh attestation verify graftwood-VERSION-x86_64-unknown-linux-gnu.tar.gz --repo graftwood/graftwood
```

The first checks the file against the sums published with the release. The second
checks that GitHub's workflow for this repository built it, from the release's tag.

## Debian and Ubuntu

```sh
sudo apt install ./graftwood_VERSION-1_amd64.deb
sudo apt install ./graftwood-server_VERSION-1_amd64.deb     # only on a machine that serves a repository
gw version
```

`git` is recommended and installed with the package, because `gw git import` and
`gw git export` run it. Remove with `sudo apt remove graftwood graftwood-server`.

## Fedora and RHEL

```sh
sudo dnf install ./graftwood-VERSION-1.x86_64.rpm
sudo dnf install ./graftwood-server-VERSION-1.x86_64.rpm    # only on a machine that serves a repository
gw version
```

Remove with `sudo dnf remove graftwood graftwood-server`. (The package manager leaves
the empty directories `/usr/share/licenses/graftwood*` behind.)

## A tarball, on Linux or macOS

```sh
curl -LO https://github.com/graftwood/graftwood/releases/download/vVERSION/graftwood-VERSION-x86_64-unknown-linux-gnu.tar.gz
tar -xzf graftwood-VERSION-x86_64-unknown-linux-gnu.tar.gz
sudo cp graftwood-VERSION-x86_64-unknown-linux-gnu/bin/* /usr/local/bin/
gw version
```

The directory also holds `LICENSE`, the dependency notices in `share/doc/`, and the
service files in `share/graftwood/` (see [Run it as a service](#run-it-as-a-service)).
Use the `-musl` file the same way for the static build.

## macOS

Open the `.dmg`, then copy the three programs from `bin/` to a directory on your
`PATH` (`INSTALL.txt` in the image says how), or use the tarball above. The programs
are not signed or notarized yet. A file downloaded in a browser is quarantined, and
macOS will refuse to run it until you clear the flag:

```sh
sudo xattr -d com.apple.quarantine /usr/local/bin/gw /usr/local/bin/graftwood-daemon /usr/local/bin/graftwood-server
```

`curl` does not set the flag, so a tarball fetched with it needs no such step.

## Windows

There is no native Windows build: the daemon needs Unix sockets, and a working copy
relies on symlinks and the executable bit. Install the Linux package inside WSL:

```sh
# in a WSL shell, on Windows on ARM use the arm64 file
sudo apt install ./graftwood_VERSION-1_amd64.deb
```

Two things differ from a native Linux machine:

- **Keep working copies in the WSL filesystem** (`~/…`), not under `/mnt/c`. Windows
  drives are often case-insensitive, which `gw` handles by refusing a checkout whose
  paths would collide, and edits made by Windows programs do not reach Linux's file
  watching, so `gw status` falls back to scanning the tree.
- **The server and the daemon run inside WSL.** A Windows program reaches them at
  `localhost`.

## Run it as a service

No package starts or enables anything, because the packages do not decide for you where to listen or who may call. The server listens on `127.0.0.1`
only, by default, and has no authentication unless you start it with `--tokens-file`; make tokens with
`graftwood-server tokens create` and put TLS in front before you change that.

### Linux, from a `.deb` or `.rpm`

The server's unit runs as a dynamic user, keeps the repository in `/var/lib/graftwood`,
and is installed but not enabled:

```sh
sudo systemctl enable --now graftwood-server
systemctl status graftwood-server
```

The daemon is a per-user unit:

```sh
systemctl --user enable --now graftwood-daemon
```

### Linux, from a tarball

Copy the units from the tarball and edit the program paths if you did not put the
programs in `/usr/local/bin`:

```sh
sudo cp graftwood-VERSION-x86_64-unknown-linux-gnu/share/graftwood/systemd/graftwood-server.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now graftwood-server
```

The server unit uses `DynamicUser` and `StateDirectory=graftwood`, so its data is in
`/var/lib/graftwood` without creating a user.

### macOS

The property lists are per-user LaunchAgents. Copy one, edit the path if the programs
are not in `/usr/local/bin`, and load it:

```sh
cp graftwood-VERSION-aarch64-apple-darwin/share/graftwood/launchd/dev.graftwood.server.plist ~/Library/LaunchAgents/
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.graftwood.server.plist
```

The server keeps its data in `~/Library/Application Support/Graftwood` and logs to
`/tmp/graftwood-server.log`. Unload it with
`launchctl bootout gui/$(id -u)/dev.graftwood.server`.

## Using it over a network

`gw` and the daemon reach an `https://` server and verify its certificate against the built-in
roots, or against a PEM file you name with `--ca-file` (or `GRAFTWOOD_CA_FILE`), which replaces
the built-in roots so a private server cannot be impersonated by a public authority. There is
no option to skip verification. A plain `http://` URL to a host that is not this machine is
refused unless you pass `--allow-insecure-http`. The server speaks only plain HTTP, so put it
behind a reverse proxy or load balancer that terminates TLS.

Set the server once instead of passing `--server` every time: `gw remote set --user URL` for
you, or `gw clone URL DIR`, which records it in the working copy's `.gw/config`. `gw remote`
prints where `gw` is looking. A URL with a user name or password is refused. For a region, run
`graftwood-cache --upstream URL` (installed with `graftwood-server`) and give each machine's
daemon `--cache http://cache:7879`; the cache serves only object reads and listens on loopback
unless you pass `--allow-remote-clients`.

See [`tiers.md`](tiers.md) for what to run where: the server behind a TLS proxy, a daemon per machine, and a regional cache.

## Using it

```sh
graftwood-server --listen 127.0.0.1:7878 --data-dir ./graftwood-data &   # or the service above
gw import ./project            # record a directory as `main`
gw clone ./copy                # or `--path dir` for one directory
```

See the [README](../README.md) for the commands.

## Uninstalling

The package manager removes a package's files (`apt remove`, `dnf remove`). For a
tarball or a disk image, delete what you copied. Neither touches a repository's data
directory or your working copies.
