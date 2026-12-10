# Graftwood distribution

- **Status:** Implemented (phase 17)
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#delivery-phases)
- **Related:** [`graftwood-packaging.md`](graftwood-packaging.md)
- **Plan:** [`../plans/graftwood-distribution.md`](../plans/graftwood-distribution.md)
- **Phase:** 17 of the [delivery phases](graftwood-architecture.md#delivery-phases)

The release attaches `.deb`, `.rpm`, `.dmg`, and tarballs with `SHA256SUMS` and attestations. This
spec turns a release into the recipes that package managers read, **without publishing anything**:
a Homebrew formula, an Arch `PKGBUILD`, and the commands to build apt and yum repositories.

## Problem

A person on macOS or Arch installs software with `brew install` or an AUR helper, and one on
Debian or Fedora with `apt` or `dnf` from a repository, not by downloading a file. Each manager reads
a recipe or an index that names the release's files and their checksums. Writing those by hand for each
release invites a wrong checksum; generating them from the release's own `SHA256SUMS` cannot.

## Goals

- Render a Homebrew formula and an Arch `PKGBUILD` for a release from its `SHA256SUMS`, with
  every checksum taken from that file and none typed.
- Say, in one document, how to publish each (a tap, the AUR, an apt repository, a yum repository)
  and what each needs that only the maintainers hold (a signing key, an account).

## Non-goals

- **Publishing.** Nothing here pushes to a tap, the AUR, or a repository, and the release workflow
  does not run it. Publishing needs accounts and a signing key, and is a maintainer's decision.
- **Building from source in the recipes.** Both install the release's own binaries, whose
  checksums the release attests; a source build is `cargo install`.
- **Windows, Nix, and other managers.**

## Proposed behavior

`.github/scripts/render-distribution.sh VERSION [SUMS]` writes, under `target/distribution/`:

| File | What it is |
| --- | --- |
| `homebrew/graftwood.rb` | a formula installing `gw`, `graftwood-daemon`, `graftwood-server`, and `graftwood-cache` from the release tarball for the machine's OS and architecture (macOS arm64, Linux amd64 and arm64) |
| `arch/PKGBUILD` | a `graftwood-bin` package for `x86_64` and `aarch64`, from the glibc tarballs |

- `SUMS` is a `SHA256SUMS` file; without it the script reads the one attached to release `vVERSION`.
- Every `sha256` in a recipe is the line for that file in `SUMS`. A file the recipe needs that is
  missing from `SUMS` fails the script, writing nothing.
- The recipes name files by the release's own names, so the script and the release workflow cannot
  drift apart without the script's test noticing.

## Invariants

- No checksum appears in a template: only a placeholder the script fills from `SUMS`.
- The script writes nothing outside `target/distribution/` and contacts the network only to read
  `SHA256SUMS` when none is given.

## Acceptance criteria

- Given a real release's `SHA256SUMS`, the formula parses as Ruby, the `PKGBUILD` parses as
  shell, and each recipe's checksums equal the file's.
- A `SUMS` missing a needed file fails and leaves no output.
- `docs/distribution.md` says how to publish each, and what is needed that this repository
  cannot supply.
