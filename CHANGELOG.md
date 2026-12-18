# Changelog

All notable changes to graftwood are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and releases follow
semantic versioning (ADR 0078). A release PR adds the section for the version
being tagged; the release workflow uses it as the GitHub release notes.

## [0.1.0] - 2026-12-18

### Added

- The graftwood core data model: content-addressed trees and blobs, changesets,
  refs, canonical encoding and integrity checks.
- Storage backends: in-memory, filesystem blobs, SQLite metadata (schema 8)
  and S3-compatible blobs.
- The authoritative server, regional cache and per-node daemon, with strict
  tiering, authentication, per-directory permissions, metrics, rate limits,
  garbage collection, integrity checking, backup and restore.
- The `gw` client: checkout, sparse checkout, workcopy, commit, update with
  conflict handling, land, rebase, revert, history, diffs, blame, search,
  webhooks, gates and CI commands without a checkout.
- `gw import` and `gw export` for git history, with the git commit mapping,
  verification tool and migration guide.
- An agent skill for `gw`, and example deployments with hardened systemd units
  and Kubernetes manifests.
- Signed `deb`, `rpm` and macOS `pkg` packaging, container image, release
  workflow and install documentation.
