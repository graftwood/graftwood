# 0081: Signing, notarization and secret handling

Status: Accepted. Roadmap: 11.4.

## Decision

- **Linux packages and repository metadata are signed with one GPG release key** (RSA 4096, signing-only subkey). Its public key is published as a release asset, committed as `packaging/keys/graftwood-release.asc`, and its fingerprint is in `docs/install.md` and `SECURITY.md`. `dpkg-sig`-style per-package signatures are not used; `deb`/`rpm` files are covered by a signed `SHA256SUMS` and by the signed repository metadata (`InRelease`, `repomd.xml.asc`, ADR 0082).
- **Signatures use `gpg --batch --pinentry-mode loopback`** in CI with the key and passphrase in the protected `release` environment. The public key is never a secret; the private key is never in the repository or in a plain repository secret.
- **macOS uses an Apple Developer ID:** Developer ID Application for the binaries (hardened runtime, timestamp) and Developer ID Installer for the product archive. Notarization uses `notarytool` with an App Store Connect API key; the ticket is stapled. Verification is `codesign --verify --deep --strict`, `spctl -a -vv`, `pkgutil --check-signature` and `xcrun stapler validate`.
- **Secrets live in a protected GitHub environment named `release`** with required reviewers and a deployment branch/tag rule (`v*` tags only). Apple certificates, GPG key/passphrase, notary credentials and the key ID are environment secrets; GitHub's OIDC token is used for GHCR and attestations, so no long-lived registry token exists. Pull requests never see the environment.
- **Key rotation and revocation:** the GPG key has a published expiry (two years) and a revocation certificate kept by the maintainer offline; a rotation adds a new key, publishes it alongside the old one, re-signs repository metadata, and documents the overlap in the runbook. A compromised key is revoked in the public keyserver and in the release notes; Apple certificates are revoked in the Apple developer portal and replaced in the environment. The runbook (11.22) lists the steps.
- **Tag signing:** release tags are signed with the same GPG release key; the workflow verifies the tag signature when it can.

## Why

One package/metadata key is what `apt` and `dnf` users already know how to verify, and a signed inventory plus signed repository metadata covers every artifact without a second package-signing format. Developer ID plus notarization is the only way macOS Gatekeeper accepts downloaded binaries. A protected environment requiring human approval is the strongest control GitHub offers for long-lived signing material; OIDC removes the registry and attestation secrets entirely. A documented expiry and revocation path limits the damage of a key leak.

## Consequences

- The release workflow cannot run unattended without approval from a reviewer on the `release` environment; dry-run PR builds need no secrets (11.16).
- `docs/install.md` publishes the fingerprint and the exact verification commands for each format and for GHCR images.
- A key loss without a revocation certificate means a new key and a new fingerprint; the runbook says so.
- Signing happens as a separate step after packaging, so unsigned artifacts can be inspected first.

## Open

- Whether repository metadata and packages use separate keys; one key now.
