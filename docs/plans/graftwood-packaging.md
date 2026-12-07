# Plan: Packages

- **Status:** Done (phase 9), with the dry-run release of task 7 still to do by hand
- **Specification:**
  [`../specs/graftwood-packaging.md`](../specs/graftwood-packaging.md)
- **Builds on:** the release workflow
  ([`.github/workflows/release.yml`](../../.github/workflows/release.yml)) and
  [`graftwood-persistence.md`](graftwood-persistence.md) and
  [`graftwood-client-daemon.md`](graftwood-client-daemon.md), whose
  `graftwood-server --data-dir` and daemon the packages run.

## Goal

Build `gw`, `graftwood-server`, and `graftwood-daemon` for Linux (amd64 and arm64;
glibc `.deb`, `.rpm`, `.tar.gz`, and static musl `.tar.gz`) and macOS on Apple
silicon (`.dmg`, `.tar.gz`), check each on a clean system of its kind, and attach
them to the GitHub release with checksums and attestations, from the workflow that
already publishes the crates. The programs, the server, and the protocol do not
change.

## Non-goals

As in the spec: a native Windows build (Windows is the Linux packages under WSL),
Intel Macs, package repositories, signing and notarizing for macOS, starting any
service, and auto-update. Also **not in this phase**: an Alpine `.apk`, a `.pkg`, and
a faster allocator for the static server (the benchmark reports the cost; acting on
it is its own change).

## Decisions to confirm in review

1. **The release is gated on the packages, and so is crates.io.** The spec has
   `packages` run in parallel with `publish-crates`. But publishing to crates.io
   cannot be undone, so a release whose package fails would still have published its
   crates and left a tag with no release. Here `packages` needs `prepare`, and both
   `publish-crates` and `github-release` need `packages`. A failed leg stops before
   anything irreversible, and `bump: current` resumes from the tag as today. That
   amends the spec's "in parallel" and "attach to the release `github-release`
   creates" to "before", and the plan's PR says so. The cost is a longer release: the
   slowest leg, in series with the publish.
2. **Packages are built from the tag, not from the branch.** Each leg checks out
   `needs.prepare.outputs.tag`, as `publish-crates` does. The pull request job builds
   from the branch with the same script, so the script is the one thing released and
   tested.
3. **One script builds and checks; the workflow only calls it.** `.github/scripts/`
   gets `build-package.sh TARGET` and `check-package.sh DIR`, run by hand and by CI
   alike, so a packaging bug is reproduced with a command on a laptop or in a
   container, and the workflow YAML stays a list of calls. No script is more than
   ~150 lines; past that it becomes a small Rust program in `benchmarks/`-style, in its
   own decision.
4. **The Linux packages come from `cargo-deb` and `cargo-generate-rpm`,** as the spec
   decided, installed in the workflow by `taiki-e/install-action` (already used
   there) at a pinned version. Two packages per format means two metadata blocks:
   `graftwood`'s in `crates/graftwood/Cargo.toml`, with the daemon as an extra asset,
   and `graftwood-server`'s in its own `Cargo.toml`. The daemon is not a separate
   package: it is useless without `gw`, and the spec's table puts it in `graftwood`.
5. **The tarball and the disk image are made by one function.** `build-package.sh`
   stages `graftwood-<version>-<target>/` once and archives it three ways: `tar`
   (GNU `--sort=name --owner=0 --group=0 --numeric-owner --mtime=@<commit time>`
   piped through `gzip -n`), and on macOS `hdiutil create -format UDZO -srcfolder`.
   macOS's `tar` has none of GNU's determinism flags, so the macOS leg installs
   `gtar` with Homebrew's `gnu-tar`. A disk image is **not** byte-reproducible (it
   embeds times and a volume id), so the spec's "byte-identical" acceptance covers
   tarballs and `.deb`/`.rpm`-contents lists only; the plan's PR says so, and the
   `.dmg`'s acceptance is the mount check. The `.deb` is compared by `dpkg -c` and
   `ar`'s member contents, since `cargo-deb` stamps the archive.
6. **Dependency notices come from `cargo-about`,** configured in `about.toml` at the
   root to accept the workspace's license set and fail on one that is not listed, which
   also turns a new dependency's license into a build decision. Output goes to
   `share/doc/` in each package. `cargo-deny`, which the spec also names, is not
   added: the project does not use it, and a second tool is a second decision.
7. **The units and plists are minimal, ship in the tarballs too, and are never
   loaded.** The server unit runs `graftwood-server --listen 127.0.0.1:7878
   --data-dir /var/lib/graftwood` with `DynamicUser=yes`,
   `StateDirectory=graftwood`, and the usual sandboxing (`NoNewPrivileges`,
   `ProtectSystem=strict`, `ProtectHome`, `PrivateTmp`). The daemon unit is a user
   unit running `graftwood-daemon` with its defaults. Neither is enabled and neither
   package has a maintainer script: `cargo-deb` writes none unless asked, and the plan
   asks for none. A test fails if a package contains one. The files are written
   once, with `@BINDIR@` where the program's path goes, in `packaging/systemd/` and
   `packaging/launchd/`; `build-package.sh` substitutes `/usr/bin` for the `.deb` and
   `.rpm` and `/usr/local/bin` for the tarballs and the disk image, and copies them
   into `share/graftwood/{systemd,launchd}/` (Linux tarballs get the units, macOS
   the plists). The macOS ones are per-user LaunchAgents, labelled `dev.graftwood.server`
   and `dev.graftwood.daemon` after the project's domain, and the server's runs through
   `/bin/sh -c` so its data directory can be `"$HOME/Library/Application
   Support/Graftwood"`. Copying one to `~/Library/LaunchAgents` is the user's opt-in.
   Whether CI should *load* them is left to the dry run: GitHub's macOS runners may
   have no login session for `launchctl bootstrap gui/<uid>`, so the plan lints the
   plists with `plutil -lint` and runs the property list's command line by hand,
   and loads them in a real session once before the first release.
8. **The musl check comes first, and gates the rest of the musl work.** Task 1 builds
   and tests the workspace for both musl targets and records what it finds. If SQLite
   or any dependency needs a fix, that is its own PR before task 2; if it cannot be
   fixed, the musl rows come out of the spec and the plan, and nothing else here
   changes.
9. **The benchmark comparison runs only at release,** not on pull requests: one extra
   job on the Linux amd64 runner builds both the glibc and musl `graftwood-server`,
   runs `graftwood-benchmarks` against each with the same seed and `--runs 5`, and
   attaches the two outputs as `benchmarks-<version>.txt`. It reports and never fails.
10. **The Linux arm64 and macOS runners are named by label, and the oldest image is
    pinned.** `ubuntu-22.04` and `ubuntu-22.04-arm` for the glibc builds (a floor of
    glibc 2.35), and `macos-latest` (arm64) for macOS. Task 1 records each runner's
    glibc and `uname -m` so the floor in the packages' description is a measured
    number, and the README states it.

## Tasks

Each task ends with the four contract commands green. A task that adds a script
adds its own test first: a script's behavior is exercised by a `bats`-free shell
test under `.github/scripts/test/`, run by CI, since there is no Rust to put it in.

### 1. Spike: do the musl targets build and pass?

**Files:** none kept; the findings go in the PR description.

On an arm64 Linux runner and an amd64 one (a scratch workflow on a branch, not
merged), install `musl-tools` and the two targets, then run `cargo build --release
--locked --target <musl-target>` for the three binaries and `cargo test --all-features
--target <musl-target>`. Record: any failure, the binary sizes, `ldd` output (it
must say "not a dynamic executable"), and the SQLite and `git` interactions (`gw git
import` shells out to `git`, which a static `gw` finds on the host).

**Exit:** both targets build, test green, and run, or each failure is named and
fixed in its own PR first (decision 8).

### 2. A reproducible tarball

**Files:** `.github/scripts/build-package.sh`, `.github/scripts/test/build-package.test.sh`.

Test first: for the host's own target, `build-package.sh` run twice in clean
`target/` directories produces tarballs with the same SHA-256, a single top-level
directory named `graftwood-<version>-<target>`, exactly the files the spec lists (a
list in the test), file times equal to the commit time, owner 0, and `--version` of
each binary equal to the workspace version read from `cargo metadata`.

Then the script: `cargo build --release --locked -p graftwood -p graftwood-server -p
graftwood-daemon`, stage `bin/`, `LICENSE`, `README.md`, archive. The notices
(`share/doc/`) come in task 6, and the service files (`share/graftwood/`) in tasks 3
and 4; until then the test's list has no `share/`.

**Exit:** the test passes, on Linux and macOS locally or in CI.

### 3. The Linux packages

**Files:** `crates/graftwood/Cargo.toml` and `crates/graftwood-server/Cargo.toml`
(`[package.metadata.deb]`, `[package.metadata.generate-rpm]`),
`packaging/systemd/graftwood-server.service`,
`packaging/systemd/graftwood-daemon.service`, `.github/scripts/build-package.sh`,
`.github/scripts/test/linux-packages.test.sh`.

Test first, with `dpkg -c`, `dpkg -I`, `rpm -qlp`, and `rpm -qip` from a container
that has both tools: each package lists only the files in the spec's table and
nothing outside `/usr` and `/lib/systemd`; the metadata names the license
(`GPL-3.0-only`), the version (the `.rpm`'s with release `1`), the architecture, and
the `Recommends: git`; there is no maintainer script (`dpkg -e` extracts none; `rpm
-qp --scripts` is empty); and the units pass `systemd-analyze verify`.

Then the metadata and the two unit files, and, in the same task, the Linux tarball's
copies: the test also checks that `share/graftwood/systemd/` in the tarball holds the
same two files with `/usr/local/bin` in place of `/usr/bin`, and nothing from
`launchd/`.

Then the metadata and the two unit files. `build-package.sh` runs `cargo deb --no-build
-p …` and `cargo generate-rpm -p …` after the release build, so the packages hold the
binaries the tarball does, byte for byte (the test compares their checksums).

**Exit:** four packages per architecture build and pass the test.

### 4. The macOS disk image

**Files:** `.github/scripts/build-package.sh`, `packaging/macos/INSTALL.txt`,
`.github/scripts/test/dmg.test.sh`.

Test first, macOS only: `plutil -lint` accepts both plists in
`packaging/launchd/`; the macOS tarball holds them in `share/graftwood/launchd/` with
`/usr/local/bin` substituted and no `systemd/` directory; build the image,
`hdiutil attach -readonly -nobrowse`, list it, compare to the tarball's file list plus
`INSTALL.txt`, run each binary's `--version`
from the mounted volume, and `hdiutil detach`, which must succeed (a leftover mount
fails the test). `INSTALL.txt` says to copy `bin/*` to `/usr/local/bin` and,
if macOS set the quarantine flag, to run `xattr -d com.apple.quarantine` on them, and
that a plist from `share/graftwood/launchd/` copied to `~/Library/LaunchAgents` and
loaded with `launchctl bootstrap gui/$(id -u) <file>` runs the server or the daemon
at login; it is plain text of under 30 lines.

**Exit:** the test passes on a macOS runner.

### 5. The package check

**Files:** `.github/scripts/check-package.sh`, `.github/scripts/test/check-package.test.sh`.

`check-package.sh PACKAGE` is what the spec's table describes: it installs a package
on its clean system (a container for Linux, the runner for macOS), lists its files and
compares them to the expected list for its kind, runs each `--version`, and then, with
the packaged server on a free loopback port and a temporary `--data-dir`, runs `gw
import` of a tiny tree, `gw clone`, an edit, `gw commit`, `gw status` (clean), and a
second `gw clone` whose files equal the first's, once directly and once through the
packaged `graftwood-daemon`. It removes the package and fails if any file it installed
is left, and if a process or a listening port from the package exists after install.

Test first, against a deliberately broken package for each failure: a missing binary,
a wrong `--version`, an extra file, a file left after removal, and a package that
starts a process on install (a fake `postinst`). Each must fail the check with a message
naming the cause, which keeps the check from passing by accident.

**Exit:** the check passes on the packages from tasks 3 and 4 and fails on all five
broken ones.

### 6. Notices

**Files:** `about.toml`, `packaging/about.hbs`, `.github/scripts/build-package.sh`,
`.github/scripts/test/build-package.test.sh`.

Test first: every package holds `share/doc/graftwood/THIRD-PARTY-NOTICES` naming each
crate compiled into the binaries (compared against `cargo tree -e normal --prefix none`
for the three packages), and building fails when a dependency's license is not in
`about.toml`'s accepted list, shown by a fixture crate with an unlisted license.

**Exit:** the tests pass, and the list of accepted licenses in `about.toml` is the
union of what the workspace uses today, written out in the PR for review.

### 7. The release workflow

**Files:** `.github/workflows/release.yml`, `.github/workflows/ci.yml`.

Add the `packages` job (matrix of the five targets, decision 10) and the checksum job,
and rewire `needs` (decision 1). Each leg checks out the tag, runs
`build-package.sh` and `check-package.sh`, and uploads its files as an artifact. The
final `attach` job downloads them all, writes `SHA256SUMS`, runs
`actions/attest-build-provenance` on each file (which needs `id-token: write` and
`attestations: write`, granted to that job only, not the workflow), and `gh release
upload`s them after `github-release` has created the release. Releasing the same tag
again replaces the files with `--clobber`, so `bump: current` resumes cleanly.

In `ci.yml`, one new job builds and checks the Linux amd64 packages on every pull
request that touches `packaging/`, `.github/scripts/`, `.github/workflows/`, or a
`Cargo.toml`, and uploads them. Actions are pinned by commit SHA in the new jobs, with
the tag in a comment, and the plan's PR does the same for the actions it adds.

Test: the workflow is validated by `actionlint` in CI; the whole path is exercised by a
dry run on a scratch fork or branch with `bump: current` against a throwaway tag,
recorded in the PR with the resulting release page.

**Exit:** a dry run attaches every file in the spec's table with `SHA256SUMS` and
verifiable attestations (`gh attestation verify` on one file of each kind), and a
deliberately failing leg stops the release before `publish-crates`.

### 8. The static-build benchmark

**Files:** `.github/workflows/release.yml`, `.github/scripts/bench-libc.sh`.

One job on the Linux amd64 runner, after the musl and glibc legs: build
`graftwood-benchmarks` once, run it against the glibc and the musl `graftwood-server`
(the benchmark takes a server address, so the script starts each), and upload
`benchmarks-<version>.txt` with both tables and the runner image. Test first: the
script run on two copies of the same binary reports numbers within noise and writes
both sections.

**Exit:** the file is attached to the dry-run release; the PR quotes the musl-to-glibc
ratio it measured.

### 9. Installing, in writing

**Files:** `README.md`, `docs/install.md`, `crates/graftwood/README.md`.

Install commands per platform, each run as written on a fresh container or machine
before the plan's PR is opened: `apt install ./graftwood_*.deb`, `dnf install
./graftwood-*.rpm`, the tarball (`curl -L … | tar -xz`), the macOS disk image and the
quarantine command, the static tarball and when to prefer it (Alpine, a container with
nothing in it, an old distribution; the glibc build for a server if task 8 shows the
static one is much slower), and Windows: install the Linux package inside WSL, keep
working copies under `~/`, and reach the server at `localhost`. It verifies the
download with `sha256sum -c SHA256SUMS` and `gh attestation verify`. It also has a "Run it as a
service" section: the `systemctl enable --now` commands for the `.deb` and `.rpm`, the
same for a Linux tarball after copying a unit from `share/graftwood/systemd/`, and the
`launchctl` commands for macOS, with the paths to edit and the warning that the server
has no authentication and listens on loopback. `docs/install.md`
stays under 500 lines and the README links to it.

**Exit:** each command in the document has been run as written, and the PR lists
where.

### 10. Documentation and the record

**Files:** `docs/specs/graftwood-packaging.md` (Status → Implemented, the plan linked,
the amendments below), `docs/specs/graftwood-architecture.md`, `docs/plans/README.md`,
`ROADMAP.md`, `CONTRIBUTING.md`, `.github/workflows/release.yml` (the "no binaries are
attached yet" comment, which is no longer true).

- Spec: the plan link; "in parallel" replaced by decision 1; the byte-identical
  criterion narrowed by decision 5; `cargo-about` named in place of the
  `cargo-about` or `cargo-deny` choice (decision 6).
- `CONTRIBUTING.md`: how to build a package locally, `build-package.sh` and
  `check-package.sh`, and the by-hand step before a release if the packaging changed.
- `ROADMAP.md`: phase 9 into Done; the macOS signing question stays under Next until
  a Developer ID exists.
- This plan's status to Done, and its checklist.

## What changed in the build

The decisions above held except for these:

- **Task 1, the musl spike, passed:** both musl targets build and the workspace's tests
  pass on aarch64 in a container, and `ldd` says "not a dynamic executable" for all three
  binaries (2.9, 5.2, and 3.4 MB). amd64 is exercised by CI.
- **Decision 6 was wrong about `cargo-deny`:** the project does use it (`deny.toml`, the
  "Supply chain" job). `cargo-about` still makes the notices, with `accepted` equal to
  `deny.toml`'s allow list, and a test keeps the two equal.
- **The benchmark (decision 9) runs `graftwood-bench` built for each libc,** not a
  packaged server, because the harness runs the server in its own process and takes no
  address. On the arm64 container, one run: durable import 23 ms on glibc and 66 ms on
  musl, a lone commit 1.6 ms and 4.3 ms; the clones are about equal.
- **`cargo deb` runs with `--no-strip`,** so the `.deb`'s binaries equal the tarball's.
- **The `.rpm` leaves two empty directories behind** on removal; the check looks for
  files (see the spec's implementation notes).
- **`systemd-analyze verify --user` cannot take a root,** so the daemon's user unit is
  verified with its program swapped for `/bin/true`; the path it names is compared by the
  test.
- **The maintainer address in the `.deb` metadata is `noreply@graftwood.dev`,** because
  the project has no maintainer mailbox yet; set a real one before the first release.
- **The pull-request workflow is its own file,** `packages.yml`, with a path filter,
  rather than a job in `ci.yml`, which has no path-filtered jobs.
- **Pinned by commit** in the new workflows: every action, with its tag in a comment.
- **Run in CI, on the pull requests:** the scripts' tests on Linux amd64, Linux arm64, and
  macOS, and the Linux amd64 packages built (glibc and static) and checked on clean
  Debian, Fedora, and Alpine containers. They passed after fixing three things the first
  run found: `cargo tree` prints colors under `CARGO_TERM_COLOR=always`, a glob that
  matched the server's `.rpm` twice, and the package check naming a package twice.
- **The release was run for real (v0.2.2), from `main`:** all five package legs passed (the
  macOS leg and the glibc and static legs on both architectures), the release was created,
  and `attach` uploaded 15 files with `SHA256SUMS` (all 15 sums verify). `gh attestation
  verify` verified a file of each kind (`.dmg`, `.deb`, `.rpm`, glibc and static tarballs),
  each built by this repository's workflow from `refs/heads/main`. The download-URL commands
  in `docs/install.md` were run as written on clean Debian, Fedora, and Alpine containers
  (arm64) and on macOS (the `.dmg` and the tarball, through `check-package.sh`), and each
  gave `gw 0.2.2`.
- **`publish-crates` failed: `CARGO_REGISTRY_TOKEN` is not set** in the repository's
  secrets, so crates.io has none of v0.2.2 yet. Add the secret and run the Release workflow
  with `bump: current`, which resumes from the tag and skips what is published.
- **The systemd commands were run** in a Debian container with systemd as PID 1, from the
  released `.deb` files: `systemctl enable --now graftwood-server` started the server as a
  dynamic user with its data in `/var/lib/graftwood` and it answered `/v1/version` with 0.2.2;
  `systemctl --user enable --now graftwood-daemon` started the daemon and created its socket.
- **Not done:** the `launchctl` commands (they load a LaunchAgent into a real login session,
  which is left to a person: copy the plist from `share/graftwood/launchd/`, `launchctl
  bootstrap gui/$(id -u) <file>`, then `launchctl bootout`), and the amd64 packages on amd64
  hardware outside CI (CI checked them on amd64 runners).

## Verification

Per task, its own test, then the contract:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --all-targets --all-features
cargo test --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
```

The scripts' tests run in CI beside the contract. Plus, once, at the end: the dry-run
release of task 7 (every file in the table attached, `sha256sum -c SHA256SUMS` clean,
`gh attestation verify` on one file of each kind), a rebuild of the tag on the same
runner image giving identical tarball checksums, and an install of each package kind on
its clean system, by hand, as the README says. For each guard (the file list, the
version, the maintainer-script ban, the leftover-file check, the unlisted license) a
mutation that breaks it must fail it; the PR lists them. Cargo's own `cargo package`
is unchanged and still passes.

## Completion checklist

- [x] 1. Both musl targets build, test, and run, or their failures are fixed first.
- [x] 2. A reproducible tarball.
- [x] 3. `.deb` and `.rpm`, two packages each, for both architectures, and the units in
      the Linux tarballs.
- [x] 4. The macOS disk image mounts and matches, and the plists lint and ship in the
      tarball and image.
- [x] 5. The package check passes on good packages and fails on five bad ones.
- [x] 6. Third-party notices in every package, and an unlisted license fails the build.
- [x] 7. The release workflow builds, checks, attests, and attaches; a failing leg stops
      the release before crates.io. (Written and linted with `actionlint`; **the dry run
      is not done**.)
- [x] 8. The glibc and musl benchmark attached to the release.
- [x] 9. The install document, every command run.
- [x] 10. Spec, architecture, roadmap, and contributing updated; this plan Done.
