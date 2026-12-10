# Plan: Distribution

- **Status:** Done (phase 17)
- **Specification:** [`../specs/graftwood-distribution.md`](../specs/graftwood-distribution.md)
- **Builds on:** [`graftwood-packaging.md`](graftwood-packaging.md), whose release files these
  recipes name.

## Goal

A script that renders a Homebrew formula and an Arch `PKGBUILD` from a release's `SHA256SUMS`,
tests that keep them honest, and a document on publishing.

## Non-goals

As in the spec: publishing, source builds, other managers.

## Design

- `packaging/distribution/homebrew/graftwood.rb.in` and `arch/PKGBUILD.in`: templates with
  `@VERSION@` and one `@SHA_<name>@` placeholder per file.
- `.github/scripts/render-distribution.sh`: reads `SUMS`, fills the templates, writes
  `target/distribution/`, fails first if a file is missing.
- `.github/scripts/test/distribution.test.sh` with a fixture `SHA256SUMS` from a real release
  (`.github/scripts/test/fixtures/SHA256SUMS-0.2.5`), run on the Linux and macOS script jobs.

## Tasks

### 1. The templates and the script

- Tests first: a real release's sums give a formula that parses as Ruby (when `ruby` is there) and
  a `PKGBUILD` that parses as shell, each recipe's checksums equal the file's, and a `SUMS` without
  one needed file fails and writes nothing.

### 2. The document

- `docs/distribution.md`: publishing each, and what it needs. Linked from `docs/install.md`.

### 3. Records

- Spec Implemented, plan Done, roadmap, architecture, indexes.

## Verification

The four contract commands, `actionlint` on the workflow, and the new script test.

## Completion checklist

- [x] 1. The templates and the script
- [x] 2. The document
- [x] 3. Records

## What changed in the build

- **Two recipes, not four.** A Homebrew formula and an Arch `PKGBUILD` are files a script can
  render honestly from `SHA256SUMS`. The apt and yum repositories are indexes built from the
  release's `.deb` and `.rpm` with a signing key only the maintainers hold, so `docs/distribution.md`
  gives the commands and names what each needs instead of a script that could not run.
- **Not run for real:** the formula parses as Ruby and the `PKGBUILD` as shell, and every checksum is
  the release's, but neither was installed from by `brew` or `makepkg`: there is no tap or AUR
  package to install from yet, and `makepkg` is not on the build machine. The first publication is
  also the first real install test.
- **An invalid first test:** the test for "a failed run writes nothing" ran after a successful run
  in the same directory, so it saw the earlier output; it now clears the directory first.

## Mutation check

| Guard | Mutation | Caught by |
| --- | --- | --- |
| Every checksum is the release's | a zero checksum rendered for each file | `distribution.test.sh` |
