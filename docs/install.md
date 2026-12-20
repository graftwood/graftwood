# Installing graftwood

graftwood ships `deb` packages for Debian and Ubuntu, `rpm` packages for Fedora
and Enterprise Linux, macOS `pkg` installers, and a container image for the
server. Every release is signed (ADR 0081); verify it before installing.

## What to install

| Host | Packages |
|---|---|
| Developer workstation or CI job | `graftwood-client` (`gw`), plus `graftwood-daemon` for a shared node |
| Regional cache host | `graftwood-cache` |
| Authoritative server | `graftwood-server` (also installs the backup and maintenance timers) |

All Linux packages create the `graftwood` system user and the data directories
on install, and keep them on upgrade and removal. Configuration lives in
`/etc/graftwood/<role>.toml` and secrets in `/etc/graftwood/<role>.env`
(mode 0600). On macOS the equivalents are under `/usr/local`.

## Verify the release

```sh
# release assets: SHA256SUMS, SHA256SUMS.asc, graftwood-release-key.asc,
# graftwood-release-key.fingerprint
gpg --import graftwood-release-key.asc
gpg --verify SHA256SUMS.asc SHA256SUMS
sha256sum -c SHA256SUMS
```

The release key fingerprint is
`5A5F644AF6B00A0BCEE51F76E0BEAF1584CA3A86`. It is also printed in the release
notes and in [`SECURITY.md`](../SECURITY.md); compare it before trusting the
key. The public key is committed as
`packaging/keys/graftwood-release.asc` and served at
<https://graftwood.dev/graftwood-release-key.asc>.

## Debian and Ubuntu

```sh
curl -fsSL https://graftwood.github.io/graftwood/apt/graftwood-release-key.asc \
  | sudo gpg --dearmor -o /usr/share/keyrings/graftwood.gpg
echo "deb [signed-by=/usr/share/keyrings/graftwood.gpg] https://graftwood.github.io/graftwood/apt stable main" \
  | sudo tee /etc/apt/sources.list.d/graftwood.list
sudo apt update
sudo apt install graftwood-client
```

To install a downloaded `.deb` directly, verify it against `SHA256SUMS.asc` and
run `sudo apt install ./graftwood-client_<version>_<arch>.deb` so its
dependencies are resolved.

## Fedora and Enterprise Linux

```sh
sudo rpm --import https://graftwood.github.io/graftwood/rpm/graftwood-release-key.asc
sudo tee /etc/yum.repos.d/graftwood.repo >/dev/null <<'REPO'
[graftwood]
name=graftwood
baseurl=https://graftwood.github.io/graftwood/rpm/$basearch
enabled=1
gpgcheck=1
repo_gpgcheck=1
gpgkey=https://graftwood.github.io/graftwood/rpm/graftwood-release-key.asc
REPO
sudo dnf install graftwood-client
```

## macOS

Open `Graftwood-<version>-signed.pkg`, or from a terminal:

```sh
pkgutil --check-signature Graftwood-<version>-signed.pkg
spctl --assess --type install -vv Graftwood-<version>-signed.pkg
sudo installer -pkg Graftwood-<version>-signed.pkg -target /
```

The installer places universal binaries in `/usr/local/bin`, configuration in
`/usr/local/etc/graftwood`, and the agent skill in
`/usr/local/share/graftwood/skills/gw`. The Linux client package installs the
same skill in `/usr/share/graftwood/skills/gw`, where `gw skill install` and
agent tools can find it. To remove it:

```sh
sudo /usr/local/share/graftwood/uninstall.sh          # keeps config and data
sudo /usr/local/share/graftwood/uninstall.sh --purge  # removes everything
```

## Tarballs

Each release also has `graftwood-<version>-linux-<arch>.tar.gz` and
`graftwood-<version>-macos-universal.tar.gz` with the four binaries, licence,
man pages, completions, default configurations and unit/plist files. Unpack
one under `/usr/local` (macOS) or `/usr` (Linux) and run `gw --version`; the
tarballs do not create the service user or install the jobs.

## Server container image

See [container.md](container.md) (and the Compose example under
`deploy/docker`). The image is published with an SBOM, a build provenance
attestation and a keyless signature; verification commands are in that page.

## Upgrades, removals and rollbacks

- **Upgrades** replace binaries and units, keep configuration files
  (`conffiles` / `%config(noreplace)` / `*.toml.default` on macOS) and never
  touch `/var/lib/graftwood` (Linux) or `/usr/local/var/lib/graftwood` (macOS).
- **Removal** stops and disables the service and removes package files; data
  directories and the `graftwood`/`_graftwood` user stay. On Debian, `purge`
  removes packaged configuration files but not data.
- **Downgrades** are refused by the server when the database schema is newer
  than the binary; restore a backup made with the newer version instead.
- **Rollback** of a bad release: pull it from the package repository (or pin
  the previous version with `apt install pkg=version` / `dnf downgrade pkg`),
  then follow the release runbook. The repository keeps previous versions.

See [release-runbook.md](release-runbook.md) for cutting and rolling back a
release and rotating keys.
