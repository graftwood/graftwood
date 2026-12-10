# Plan: Distribution

- **Status:** In progress (phase 17)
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

- [ ] 1. The templates and the script
- [ ] 2. The document
- [ ] 3. Records
