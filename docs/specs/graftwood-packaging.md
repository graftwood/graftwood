# Graftwood packages

- **Status:** Implemented (phase 9), except the by-hand release dry run; see the plan
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#delivery-phases)
- **Builds on:** [`graftwood-client-daemon.md`](graftwood-client-daemon.md), whose
  daemon is Unix-only, and the release workflow in
  [`.github/workflows/release.yml`](../../.github/workflows/release.yml)
- **Plan:** [`../plans/graftwood-packaging.md`](../plans/graftwood-packaging.md)
- **Phase:** 9 of the delivery phases

This spec covers building installable packages of `gw`, `graftwood-server`, and
`graftwood-daemon` for the platforms Graftwood supports, and attaching them to each
release. It adds a build job to the release workflow, the metadata the package
tools read, and the tests that check what is in a package. The engine, the server,
and the protocol do not change.

## Problem

Today the only way to get `gw` is `cargo install graftwood`, which needs a Rust
toolchain and a C compiler (SQLite is compiled from source) and takes minutes. The
server and the daemon cannot be installed that way at all: they are not published
(`publish = false`). A team that wants to try Graftwood on a laptop, or run a server
on a machine, has to clone the repository and build it. The release workflow says
so: *no binaries are attached yet*.

People who evaluate a version control system install it from a package, not from
source. A package is also the unit that operators can audit, pin, and roll back.

## Goals

- **Build the same three programs for every supported platform**: `gw`,
  `graftwood-server`, and `graftwood-daemon`.
- **Cover these platforms:**

  | Platform | Target triple | Formats |
  | --- | --- | --- |
  | Linux, amd64 | `x86_64-unknown-linux-gnu` | `.deb`, `.rpm`, `.tar.gz` |
  | Linux, arm64 | `aarch64-unknown-linux-gnu` | `.deb`, `.rpm`, `.tar.gz` |
  | Linux, amd64, static | `x86_64-unknown-linux-musl` | `.tar.gz` |
  | Linux, arm64, static | `aarch64-unknown-linux-musl` | `.tar.gz` |
  | macOS, Apple silicon | `aarch64-apple-darwin` | `.dmg`, `.tar.gz` |
  | Windows, 64-bit | the Linux amd64 packages, run under WSL | (see [Windows](#windows)) |

- **Attach every package to the GitHub release** of the tag it was built from, with
  checksums and a build attestation, from the same workflow that publishes the
  crates, so a release is all or nothing.
- **Build from the tag, reproducibly.** A package is built from `Cargo.lock` at the
  release commit with `--locked`, so rebuilding the tag gives the same files.
- **Prove each package works** by installing it on a clean system of its kind and
  running a clone, an edit, and a commit against a server from the same package.
- **Say how to install it**, per platform, in the README, including Windows.

## Non-goals

- **A native Windows build.** `graftwood-daemon` refuses to compile off Unix
  (`compile_error!`) and `gw`'s link to it is a Unix socket, and a working copy
  leans on symlinks and the executable bit. Windows users run Graftwood under
  WSL, and a native port is not planned. If it ever is, it is a separate project
  with its own spec: the daemon's socket would need replacing, checkouts would need
  their symlink and mode semantics worked out, and the watcher would need to work
  across the Windows drives.
- **Intel Macs, 32-bit systems, FreeBSD, and other Linux architectures.** They can
  build from source.
- **Package repositories and managers**: an apt or yum repository, a Homebrew tap,
  Nix, a container image. A release's files are what they would be made from.
- **Signing for macOS** (Developer ID, notarization). See
  [Open questions](#open-questions).
- **Starting services.** No package starts or enables a server or a daemon.
- **Auto-update.** Upgrading is the package manager's job.

## Proposed behavior

### What a package holds

Every `.tar.gz` holds, under one directory named for the release and target:

```text
graftwood-0.3.0-aarch64-apple-darwin/
├── bin/
│   ├── gw
│   ├── graftwood-daemon
│   └── graftwood-server
├── LICENSE
├── README.md
└── share/
    ├── doc/…              # the license notices of the dependencies that ship in the binaries
    └── graftwood/
        ├── systemd/       # Linux tarballs: graftwood-server.service, graftwood-daemon.service
        └── launchd/       # macOS: dev.graftwood.server.plist, dev.graftwood.daemon.plist
```

The tarball and the disk image carry the service files the platform's own init system
reads, **as files to copy, never installed**: a Linux tarball has the two systemd
units, a macOS one the two launchd property lists. Their `ExecStart` and
`ProgramArguments` name `/usr/local/bin`, where `INSTALL.txt` and the README tell the
user to put the binaries, and the README says to edit the path if they put them
elsewhere. Nothing loads or enables them. On macOS both are per-user LaunchAgents,
because the server's data and the daemon's socket belong to one user: the server runs
`graftwood-server --listen 127.0.0.1:7878` with its data in `~/Library/Application
Support/Graftwood`, through `/bin/sh -c`, since a property list does not expand `~`.
Copying a plist into `~/Library/LaunchAgents` is the opt-in, and the plists are not
set to start at login until the user loads them.

Names are `graftwood-<version>-<target-triple>.tar.gz`, with the version the workspace
version and no leading `v`.

The macOS `.dmg`, `graftwood-<version>-aarch64-apple-darwin.dmg`, is a compressed disk
image (`hdiutil create -format UDZO`) that holds the same directory as the tarball
and a short `INSTALL.txt`: copy `bin/*` to a directory on the `PATH`, such as
`/usr/local/bin`, and remove the quarantine flag if macOS set one. A disk image
cannot run an installer and cannot change the `PATH`, so it is a tidy container for
people who download in a browser and a Finder window, not an installer; the tarball
stays for scripts and `curl`.

The Linux `.deb` and `.rpm` are two packages each, so a laptop does not get a server:

| Package | Holds | Depends on |
| --- | --- | --- |
| `graftwood` | `/usr/bin/gw`, `/usr/bin/graftwood-daemon`, a systemd *user* unit for the daemon (not enabled), the license | nothing beyond libc, and `git` as a recommendation, for `gw git` |
| `graftwood-server` | `/usr/bin/graftwood-server`, a systemd unit that runs it as a dynamic user with `StateDirectory=graftwood` and `--listen 127.0.0.1:7878` (not enabled), the license | nothing beyond libc |

The server listens on loopback by default and has no authentication, so a package
that started it, or opened a port, would be a hazard. Neither does either.

### Building

The release workflow gains a `packages` job, before `github-release`
(which waits for it, so a failed leg stops the release), that runs a matrix, one runner per target:

| Target | Runner |
| --- | --- |
| `x86_64-unknown-linux-gnu` | `ubuntu-latest` |
| `aarch64-unknown-linux-gnu` | the Linux arm64 runner GitHub offers for public repositories |
| `x86_64-unknown-linux-musl` | `ubuntu-latest`, with `musl-tools` |
| `aarch64-unknown-linux-musl` | the Linux arm64 runner, with `musl-tools` |
| `aarch64-apple-darwin` | a macOS arm64 runner |

Each runs `cargo build --release --locked` for the three binaries, builds a tarball
with a fixed file order, owner, and modification time (the commit time), and on Linux
builds the `.deb` and `.rpm` from metadata kept in each crate's `Cargo.toml`
(`[package.metadata.deb]` and `[package.metadata.generate-rpm]`). Building natively
on each architecture means no cross-compiler and no emulation, and it is the only
way SQLite's C code is built by the compiler it will run under.

The `gnu` binaries link the C library dynamically. They are built on the oldest
runner image GitHub offers, so they run on the glibc of every distribution still
supported, and the packages state that floor.

The `musl` binaries are linked statically, SQLite included, so a musl tarball runs
on any Linux of its architecture with a kernel recent enough, whatever its C library:
Alpine, a distroless or `scratch` container, or a distribution older than the glibc
floor. They are tarballs only. A `.deb` or `.rpm` belongs to a distribution's own
C library, and an Alpine `.apk` is not planned. The `.deb`, `.rpm`, and glibc
tarballs are the default; the README says when the static one is the better choice.

Nothing in the workspace is known to need glibc, but the musl targets have never been
built here, so the plan's first task is to build and test the workspace for both, and
it is not carried further until that passes.

musl's memory allocator is slower than glibc's. The server allocates a good deal, so
each release measures it: the benchmark in `benchmarks/` runs against both builds on
the same runner, and the two sets of numbers are published beside the release's
files. They are information, not a gate. If the static server proves much slower, the
README says to prefer the glibc build for a server, and a faster allocator is its own
change, with its own dependency decision.

A final job gathers every file, writes `SHA256SUMS`, attaches a build provenance
attestation to each file, and uploads them to the release the `github-release` job
creates. If any matrix leg fails, the release is not published and the tag is
left for `bump: current` to resume, as it is today.

### Checking a package

Each leg, before it uploads, installs what it built on a clean system and runs it:

| Package | Installed on |
| --- | --- |
| `.deb` | a `debian:stable` container |
| `.rpm` | a `fedora:latest` container |
| `.tar.gz` (Linux, glibc) | a minimal container and unpacked into a fresh directory |
| `.tar.gz` (Linux, musl) | an `alpine:latest` container, and a container with nothing in it but the unpacked directory, to show that it needs no library |
| `.tar.gz` (macOS) | the macOS runner, in a fresh directory |
| `.dmg` (macOS) | the macOS runner: mounted read-only with `hdiutil attach`, its files listed and compared, and the programs run from the mounted image |

The check lists the package's files and compares them with the lists above, runs
`<program> --version` for each binary and compares it with the release version, then
starts the packaged server and does what a user would: `gw import`, `gw clone`, an
edit, `gw commit`, `gw status`, and a `gw clone` of the result, with and without the
packaged daemon in front. It runs the same script on every platform.

On pull requests, one leg, Linux amd64, builds and checks the packages from the
branch and uploads them as workflow artifacts, so a change to the packaging is seen
before a release depends on it.

### Windows

Windows 64-bit users install the Linux amd64 `.deb` (or `.tar.gz`) inside a WSL
distribution, and WSL on Windows on ARM takes the arm64 package. The README says so,
with the commands. Two things are different from a native Linux machine, and the
README names them:

- **Keep working copies in the WSL filesystem** (`~/…`), not under `/mnt/c`. The
  Windows drives are often case-insensitive, which `gw` detects and handles by
  refusing a checkout whose paths would collide, and edits made from Windows tools
  do not reach Linux's file-watching, so the daemon's journal cannot see them and `gw
  status` falls back to scanning the tree.
- **The server and the daemon run inside WSL**, and a Windows program reaches them at
  `localhost`.

### Versions and naming

All three programs report the workspace version. The release workflow already sets
it from the `bump` input; packages are built after that commit and tag exist, from
the tag, so no package can name a version that was not released. The `.deb` version
is the workspace version; the `.rpm` version is the same with release `1`.

## Invariants and constraints

- **Built from the tag.** A package's files are a function of the tag and the build
  image; no step reads anything but the checkout and the toolchain.
- **Complete or absent.** A release has every package in the table or none.
- **No surprises in a package.** The files it installs are exactly the listed ones,
  none outside `/usr` and `/lib/systemd` (or the tarball's own directory), and no
  maintainer script starts, enables, or configures anything.
- **The license travels with the binary.** The project is GPL-3.0-only. Every package
  carries the license and the notices of the dependencies compiled into it (from
  `cargo-about`; the project's `deny.toml` keeps the license policy, and `about.toml`'s
  accepted list is tested equal to it), and the release carries the tag, which is the source
  that corresponds to the binaries.
- **No network at run time** beyond what the user asks of `gw` and the server.
- **No new behavior in the programs to suit the package.** Anything the packaging
  needs from the code, such as `--version` on every binary, is its own change.

## Acceptance criteria

Packaging is accepted when, for a release made from a tag:

- the release has, for each row of the platform table, the files it lists, with
  `SHA256SUMS` and an attestation for each, and a `.deb` and an `.rpm` each for
  `graftwood` and `graftwood-server`;
- `sha256sum -c SHA256SUMS` passes, and rebuilding the tag on the same runner image
  gives byte-identical tarballs (the `.dmg` is not byte-reproducible, because the image embeds
  times and a volume id; its check is that it mounts and matches the tarball);
- every package passes its check above on its clean system, on the architecture it was
  built for, and the `.dmg` mounts, holds the same files as the macOS tarball plus
  `INSTALL.txt`, and unmounts cleanly;
- each binary's `--version` equals the release version, including the static ones,
  which also pass `ldd` as "not a dynamic executable";
- the release has the benchmark numbers for the glibc and musl builds of the same
  version, taken on the same runner;
- `dpkg -c` and `rpm -qlp` list only the files in the table, `dpkg -I` and `rpm -qip`
  show the license and the dependencies in the table, and installing and then
  removing a package leaves no file behind;
- installing a package starts no process and opens no port;
- the Linux tarballs hold the two systemd units and the macOS tarball and disk image the
  two launchd plists, in `share/graftwood/`, and `systemd-analyze verify` accepts the
  units and `plutil -lint` the plists; none is installed, loaded, or enabled by
  unpacking;
- the README's install commands for each platform, run as written on a fresh machine
  or container of that kind, give a working `gw version`. The Windows instructions
  install the Linux package inside WSL, so the Linux check covers them.

## Decisions

Settled by the maintainers, and so no longer open:

- **Two packages for Linux**, `graftwood` (`gw` and the daemon) and
  `graftwood-server`, as the table above has them, so a laptop does not install a
  server.
- **No Intel Macs.** macOS is Apple silicon only.
- **Static musl tarballs** for Linux amd64 and arm64, beside the glibc packages, with
  the allocator's cost measured and published, not gated.
- **A macOS `.dmg`**, not a `.pkg`, beside the tarball, as described above.
- **No native Windows port.** Windows is WSL and the Linux packages.
- **`cargo-deb` and `cargo-generate-rpm` build the Linux packages**, with their
  metadata in each crate's `Cargo.toml`, rather than `nfpm`.
- **No test under WSL in CI.** WSL runs the Linux packages as they are, so the
  standard Linux checks stand for it. The README says how to install there.

## Implementation notes

Where the build settled what the draft left open. The
[plan](../plans/graftwood-packaging.md) has the reasoning.

- **The release is gated on the packages.** `packages` runs after `prepare`, and
  `github-release` waits for it; an `attach` job, after the release
  exists, writes `SHA256SUMS`, attests each file, and uploads them with `--clobber`.
- **One script builds, one checks.** `.github/scripts/build-package.sh TARGET` and
  `check-package.sh PACKAGE...` are what the release and the pull-request workflow
  (`packages.yml`) both run, and what a person runs on a laptop; their tests are in
  `.github/scripts/test/`.
- **Both musl targets build and pass the workspace's tests** (checked on arm64 in a
  container; amd64 is checked by CI).
- **The `.deb` is built with `--no-strip`**, so its binaries are the tarball's, byte for
  byte, and the check compares them.
- **An `.rpm` leaves empty directories behind** (`/usr/share/licenses/graftwood*`),
  because `cargo-generate-rpm` does not make a package own the directories it creates.
  The check looks for files, not directories.
- **The benchmark compares builds of `graftwood-bench`,** not a packaged server, because
  the harness runs the server in its own process. Built for glibc and for musl and run on
  one runner, it measures what the C library does to the whole stack.
- **The notices are generated for the whole workspace** (without dev and build
  dependencies), a superset of the three programs' dependencies.

## Open questions

- **macOS signing.** An unsigned binary, tarball, or disk image downloaded in a browser is quarantined, and
  Gatekeeper refuses to run it until the user clears the flag. `curl | tar` does not
  set it. Signing and notarizing needs an Apple Developer ID. A maintainer is looking
  into getting one; until the project has it, the packages are unsigned and the README
  documents `xattr -d com.apple.quarantine`.

- **No crates.io publish.** The `publish-crates` job was removed from the release workflow after
  v0.2.2: the project focuses on release binaries, and distribution through package managers
  (Homebrew, apt, yum, paru) and crates.io is a later decision.
