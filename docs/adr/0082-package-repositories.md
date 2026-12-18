# 0082: Package repositories on GitHub Pages

Status: Accepted. Roadmap: 11.18.

## Decision

- **The `apt` and `dnf` repositories are served from GitHub Pages** of this repository, on the `gh-pages` branch: `https://graftwood.github.io/graftwood-fresh/apt/` and `https://graftwood.github.io/graftwood-fresh/rpm/`. They are public, HTTPS, and published by the release workflow with the workflow token. A custom domain can be added later without changing the layout by adding a `CNAME` file.
- **apt layout:** a flat repository in `apt/` with distribution `stable` and component `main` for `amd64` and `arm64`. `dpkg-scanpackages --multiversion` generates `Packages` and `Packages.gz`; `Release` lists their checksums and is signed as both `InRelease` (clearsign) and `Release.gpg`. Users pin the key with `signed-by=/usr/share/keyrings/graftwood.gpg`.
- **rpm layout:** `rpm/x86_64/` and `rpm/aarch64/`, each with `createrepo_c` metadata; `repodata/repomd.xml` is detached-signed to `repodata/repomd.xml.asc`. The `.repo` file sets `gpgcheck=1`, `repo_gpgcheck=1` and points `gpgkey` at `rpm/graftwood-release-key.asc`.
- **The public key** is copied to `apt/`, `rpm/` and the repository root (and to every release as an asset), with its fingerprint in the release notes and `docs/install.md`.
- **Old versions are kept** in the repository; pruning is a later decision once the size matters. Publishing merges the new packages into the existing `gh-pages` tree and commits once; a failed build never replaces the live metadata.
- **Hosting was chosen over per-project hosting:** GitHub Pages needs no extra service or secret, the release workflow can push to it with its own token, and the repository can move to a CDN or a separate repository later behind the same URL path (the URLs are documented, not baked into packages).

## Why

The project already lives on GitHub, so Pages is the simplest hosting that gives HTTPS and a stable public URL without another credential or budget line. Flat apt and standard dnf metadata are what `apt` and `dnf` consume, and signing both metadata files is what lets users verify the repository itself rather than only each package.

## Consequences

- Repository publication is a release-workflow job after the draft release; enabling Pages from the `gh-pages` branch is a one-time repository setting in the runbook (11.22).
- The release environment must have the GPG key (for metadata signing) and the workflow needs `contents: write`.
- Old packages accumulate in git history of `gh-pages`; a future task can prune or move metadata to a branch-per-release layout.

## Open

- Whether to serve the repositories from a custom domain or a CDN, and when to prune old versions.
