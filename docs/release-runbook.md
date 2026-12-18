# Release runbook

How to cut a release, roll one back and rotate the signing material. The
decisions behind it are ADRs 0078–0084; the workflow is
`.github/workflows/release.yml`.

## One-time setup

- **GPG release key:** RSA 4096 signing key with a two-year expiry, created
  offline. Keep the revocation certificate offline. Store the armored secret
  key and its passphrase as the `release` environment secrets
  `GPG_PRIVATE_KEY` and `GPG_PASSPHRASE`.
- **Apple:** a Developer ID Application certificate and a Developer ID
  Installer certificate, exported together as a password-protected `.p12`.
  Store its base64 in `APPLE_CERTIFICATES_P12_BASE64`, the password in
  `APPLE_CERTIFICATES_PASSWORD`, the identity names in
  `APPLE_APPLICATION_IDENTITY` and `APPLE_INSTALLER_IDENTITY`. Create an App
  Store Connect API key with notary access; store its base64 `.p8` in
  `APPLE_API_KEY_BASE64`, and `APPLE_API_KEY_ID` and `APPLE_API_ISSUER`.
- **GitHub environment:** create `release` with required reviewers and a
  deployment rule allowing only `v*` tags. No other workflow may use it.
- **Pages:** enable GitHub Pages from the `gh-pages` branch (workflow pushes
  it). The `publish-repo` job creates the branch on the first release.
- **GHCR:** after the first image publish, make
  `ghcr.io/graftwood/graftwood-server` public and link it to the repository
  (package settings), and add the retention rule for untagged/`edge` images.
- Branch protection on `main` and the `release` environment are the only
  controls that keep release secrets out of pull requests.

## Cut a release

1. **Changelog PR:** add the `## [X.Y.Z] - YYYY-MM-DD` section to
   `CHANGELOG.md` (Keep a Changelog form). For a pre-release use
   `vX.Y.Z-rc.N`; the tag and the section must match. Merge it to `main` with
   green CI.
2. **Tag:** from an up-to-date `main`, create a signed tag:
   ```sh
   scripts/release/cut-release.sh vX.Y.Z --dry-run   # checks tree and changelog
   scripts/release/cut-release.sh vX.Y.Z
   ```
   The script checks a clean tree, the changelog section and an unused tag,
   then creates and pushes a signed tag.
3. **Approve:** the tag starts the workflow. Approve the `release`
   environment deployments (Linux packages, macOS installer, draft release,
   repository publish). A pre-release tag is published as a pre-release and
   must not be marked latest.
4. **Verify the draft release:** it must contain:
   - `graftwood-*_<version>_amd64.deb`, `*_arm64.deb`, `*.x86_64.rpm`,
     `*.aarch64.rpm`, and `Graftwood-<version>-signed.pkg`;
   - `SHA256SUMS`, `SHA256SUMS.asc`, `graftwood-release-key.asc` and
     `graftwood-release-key.fingerprint`;
   - `graftwood-sbom.spdx.json`;
   - a GitHub build provenance attestation for every file
     (`gh attestation verify <file> --repo graftwood/graftwood-fresh`).
   Check `gpg --verify SHA256SUMS.asc SHA256SUMS` and
   `sha256sum -c SHA256SUMS`.
5. **Publish:** mark the draft as published (and latest for a stable release).
   Confirm the apt and dnf metadata on GitHub Pages was signed and committed
   by `publish-repo`, and that the container image was published and signed
   (ADR 0084).
6. **Smoke test on a clean machine:** follow `docs/install.md` to install the
   client and server from the repositories, run `gw --version`, and check the
   key signature.

## Roll back a bad release

- **Before publishing (draft):** delete the tag and the draft release, fix the
  problem, bump the patch version (or the same pre-release number) and start
  again. Nothing was public.
- **Packages:** keep the previous version pinned (`apt install
  graftwood-client=<previous>` or `dnf downgrade graftwood-client`). To stop
  new installs, remove the bad files from `gh-pages/apt` or the architecture
  directory in `gh-pages/rpm`, regenerate the metadata, sign it again and
  commit. Do not rewrite old packages in place; publish a fixed version.
- **Container:** move the `X.Y` and `latest` tags back to the previous digest,
  and publish a fixed image for the patch release. Keep the bad digest
  untagged for retention.
- **Draft release:** delete the release and tag if it has not been announced.
- **Security issue:** publish an advisory, remove the affected version from
  the repositories, and ship a patch release.

## Rotate the GPG key

1. Create a new key offline; publish its public key and fingerprint in the
   release notes and `docs/install.md`.
2. Add the new key to `packaging/debian/overrides`/documentation as needed;
   keep the old public key available so existing releases still verify.
3. Re-sign the repository metadata with the new key (publish a new release or
   run `publish-repo` after changing the secret), so `apt`/`dnf` trust it.
4. Revoke the old key on the keyserver and in the release notes once the
   overlap window ends. Update `SECURITY.md` with the new fingerprint.

## Rotate Apple certificates

Revoke the old certificate in the Apple developer portal, create a new
Developer ID certificate, update the `APPLE_*` secrets in the `release`
environment, and cut a release to verify signing and notarization. Notarized
tickets on old releases remain valid.
