# 0083: Plain tarballs, no Homebrew tap, no cache or daemon images

Status: Accepted. Roadmap: 11.24.

## Decision

- **Releases include plain `.tar.gz` archives** for Linux x86_64, Linux aarch64 and macOS universal alongside the native packages. They contain the four binaries (`gw`, `graftwood-server`, `graftwood-cache`, `graftwood-daemon`), the licence, man pages and shell completions. They are for hosts without a package manager and for inspecting a release.
- **No Homebrew tap** for now. A formula would duplicate the macOS installer's install, service and uninstall rules, and the signing/notarization chain already covers macOS. Add one if a real workflow asks for it.
- **Container images are published only for `graftwood-server`.** The cache and daemon are latency-sensitive local tiers whose value comes from running close to jobs; a container adds a network hop and does not make them easier to run than the package. The server image is defined in ADR 0084.

## Why

Tarballs are cheap to produce and give a fallback when apt, dnf or the macOS installer is not available. Deliberately declining a tap and cache/daemon images keeps the release surface small: every extra channel has to be signed, scanned, tested and maintained.

## Consequences

- The release workflow attaches the tarballs to the same draft release and includes them in `SHA256SUMS`.
- A Homebrew tap or cache/daemon images are future work with their own ADR if they are wanted.
