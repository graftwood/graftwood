# 0078: Release policy

Status: Accepted. Roadmap: 11.1.

## Decision

- **Versioning is semantic versioning.** While the major version is 0, a minor release (`0.Y.0`) may change the CLI, the wire protocol within its version rules (ADR 0052), configuration keys and storage formats; a patch (`0.x.Y`) fixes bugs without breaking them. From `1.0.0` the normal semantic-versioning rules apply.
- **Tags are annotated git tags named `vX.Y.Z`,** pre-releases `vX.Y.Z-rc.N`. The tag is the release trigger; the package version is `X.Y.Z` (rc becomes `X.Y.Z~rcN` in Debian/RPM ordering and `X.Y.Z-rc.N` elsewhere). The release key signs the tag when it is created (ADR 0081).
- **Channels:** a stable release (`vX.Y.Z`) is the `latest` channel; a pre-release (`-rc.N`) is published for testing only and never becomes `latest`. Every push to `main` publishes the container's `edge` tag (ADR 0084).
- **The changelog is curated in `CHANGELOG.md`** in Keep a Changelog form. A release PR writes the `## [X.Y.Z] - YYYY-MM-DD` section; the release workflow extracts that section as the GitHub release body and refuses a tag whose section is missing or whose version differs from the tag.
- **Supported platforms and baselines:** Linux x86_64 and aarch64 with glibc 2.34 or newer (Rocky/AlmaLinux 9, Debian 12, Ubuntu 22.04 and 24.04, Fedora 40 and newer); macOS 13 or newer on arm64 and x86_64, shipped as a universal binary. Windows is not supported.
- **Support window:** the latest stable release and the previous minor receive security fixes; pre-releases are unsupported. `SECURITY.md` states this and how fixes ship.

## Why

0.x is the honest version while the CLI and storage are still settling, and semantic versioning gives operators an upgrade rule they can automate. One tag format, one curated changelog and a clear stable/pre-release split keep the release workflow and the container tag scheme simple. glibc 2.34 is the oldest supported distribution's libc (Enterprise Linux 9); building in AlmaLinux 9 there avoids shipping a private libc.

## Consequences

- Every release PR updates `CHANGELOG.md`; the release workflow fails early if it did not.
- Debian and RPM versions distinguish pre-releases with `~` so a stable release sorts after its release candidates.
- macOS 13 is the deployment target for both architectures.
- Dropping or adding a platform is a release-policy change (new ADR), not a workflow tweak.

## Open

- Whether a long-term-support branch is ever offered; nothing now.
