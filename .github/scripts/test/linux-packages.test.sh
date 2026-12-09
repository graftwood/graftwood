#!/usr/bin/env bash
# Tests the Linux packages for this machine's glibc target: two `.deb` and two `.rpm`
# that hold only the files the spec lists, carry the license and the dependencies the
# spec names, have no maintainer script, and hold the same binaries as the tarball.
# Needs dpkg, rpm, and systemd-analyze, which the build container has.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fail() { echo "FAIL: $1" >&2; exit 1; }

target="$(rustc -vV | sed -n 's/^host: //p')"
[[ "$target" == *-linux-gnu ]] || { echo "skip: $target has no .deb or .rpm"; exit 0; }
version="$(cargo metadata --format-version 1 --no-deps | jq -r '.packages[] | select(.name == "graftwood") | .version')"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
out="$scratch/out"
CARGO_TARGET_DIR="$scratch/target" .github/scripts/build-package.sh "$target" "$out" >/dev/null

case "$target" in
  x86_64-*) deb_arch=amd64; rpm_arch=x86_64 ;;
  aarch64-*) deb_arch=arm64; rpm_arch=aarch64 ;;
  *) fail "no package architecture for $target" ;;
esac

sorted() { LC_ALL=C sort; }
sha() { sha256sum "$1" | cut -d' ' -f1; }

expect_graftwood="/usr/bin/gw
/usr/bin/graftwood-daemon
/usr/lib/systemd/user/graftwood-daemon.service
/usr/share/doc/graftwood/copyright
/usr/share/doc/graftwood/THIRD-PARTY-NOTICES"
expect_server="/usr/bin/graftwood-server
/usr/bin/graftwood-cache
/usr/lib/systemd/system/graftwood-server.service
/usr/share/doc/graftwood-server/copyright
/usr/share/doc/graftwood-server/THIRD-PARTY-NOTICES"

deb_files() { dpkg-deb -c "$1" | awk '{print $NF}' | sed 's|^\./|/|' | grep -v '/$' | sorted; }
rpm_files() { rpm -qlp "$1" | sorted; }

for package in graftwood graftwood-server; do
  deb="$out/${package}_${version}-1_${deb_arch}.deb"
  [[ -f "$deb" ]] || deb="$(ls "$out"/"${package}"_*.deb 2>/dev/null | head -1)"
  [[ -f "$deb" ]] || fail "no .deb for $package in $out: $(ls "$out")"
  rpm="$(ls "$out"/"${package}"-"${version}"-1.*.rpm 2>/dev/null | head -1)"
  [[ -f "$rpm" ]] || fail "no .rpm for $package in $out: $(ls "$out")"

  if [[ "$package" == graftwood ]]; then want="$expect_graftwood"; else want="$expect_server"; fi
  want_deb="$(sorted <<<"$want")"
  want_rpm="$(sorted <<<"$(sed 's|^/usr/share/doc/\(graftwood[a-z-]*\)/copyright$|/usr/share/licenses/\1/LICENSE|; s|^/usr/share/doc/\(graftwood[a-z-]*\)/THIRD-PARTY-NOTICES$|/usr/share/licenses/\1/THIRD-PARTY-NOTICES|' <<<"$want")")"
  [[ "$(deb_files "$deb")" == "$want_deb" ]] || fail "$deb holds:
$(deb_files "$deb")
not:
$want_deb"
  [[ "$(rpm_files "$rpm")" == "$want_rpm" ]] || fail "$rpm holds:
$(rpm_files "$rpm")
not:
$want_rpm"

  # Metadata: name, version, architecture, license, and the git recommendation.
  info="$(dpkg-deb -I "$deb")"
  grep -q "^ *Package: $package$" <<<"$info" || fail "$deb has the wrong name"
  grep -q "^ *Version: ${version}-1\?$\|^ *Version: ${version}$" <<<"$info" || fail "$deb has the wrong version: $(grep Version <<<"$info")"
  grep -q "^ *Architecture: $deb_arch$" <<<"$info" || fail "$deb has the wrong architecture"
  if [[ "$package" == graftwood ]]; then
    grep -q '^ *Recommends: git' <<<"$info" || fail "$deb does not recommend git"
  else
    ! grep -q '^ *Recommends:' <<<"$info" || fail "$deb recommends something"
  fi
  [[ "$(rpm -qp --qf '%{VERSION}-%{RELEASE}' "$rpm")" == "${version}-1" ]] || fail "$rpm has the wrong version"
  [[ "$(rpm -qp --qf '%{LICENSE}' "$rpm")" == "GPL-3.0-only" ]] || fail "$rpm has the wrong license"
  [[ "$(rpm -qp --qf '%{ARCH}' "$rpm")" == "$rpm_arch" ]] || fail "$rpm has the wrong architecture"
  if [[ "$package" == graftwood ]]; then
    [[ "$(rpm -qp --recommends "$rpm")" == *git* ]] || fail "$rpm does not recommend git"
  fi

  # No maintainer script: nothing starts, enables, or configures anything.
  mkdir "$scratch/control-$package"
  dpkg-deb -e "$deb" "$scratch/control-$package"
  for script in preinst postinst prerm postrm config; do
    [[ ! -e "$scratch/control-$package/$script" ]] || fail "$deb has a $script maintainer script"
  done
  scripts="$(rpm -qp --scripts "$rpm" | grep -v '^$' || true)"
  [[ -z "$scripts" ]] || fail "$rpm has scriptlets: $scripts"

  # The binaries are the tarball's, byte for byte.
  mkdir "$scratch/data-$package"
  dpkg-deb -x "$deb" "$scratch/data-$package"
done

tarball="$out/graftwood-${version}-${target}.tar.gz"
mkdir "$scratch/tar"; tar -xzf "$tarball" -C "$scratch/tar"
tardir="$scratch/tar/graftwood-${version}-${target}"
for bin in gw graftwood-daemon; do
  [[ "$(sha "$scratch/data-graftwood/usr/bin/$bin")" == "$(sha "$tardir/bin/$bin")" ]] || fail "$bin in the .deb differs from the tarball's"
done
[[ "$(sha "$scratch/data-graftwood-server/usr/bin/graftwood-server")" == "$(sha "$tardir/bin/graftwood-server")" ]] || fail "graftwood-server in the .deb differs from the tarball's"

# The packaged units name /usr/bin, and systemd accepts them once the binaries are
# where they say.
grep -q '^ExecStart=/usr/bin/graftwood-server ' "$scratch/data-graftwood-server/usr/lib/systemd/system/graftwood-server.service" || fail "the server unit does not run /usr/bin/graftwood-server"
grep -q '^ExecStart=/usr/bin/graftwood-daemon$' "$scratch/data-graftwood/usr/lib/systemd/user/graftwood-daemon.service" || fail "the daemon unit does not run /usr/bin/graftwood-daemon"
if command -v systemd-analyze >/dev/null; then
  root="$scratch/root"
  mkdir -p "$root"
  # systemd looks up the targets a unit orders itself after, so the root needs the
  # distribution's own, beside the packaged files.
  mkdir -p "$root/usr/lib/systemd"
  cp -a /usr/lib/systemd/system "$root/usr/lib/systemd/system"
  cp -a "$scratch/data-graftwood/." "$root/"; cp -a "$scratch/data-graftwood-server/." "$root/"
  systemd-analyze verify --root="$root" "$root/usr/lib/systemd/system/graftwood-server.service" || fail "systemd rejects the server unit"
  mkdir -p "$scratch/run" && chmod 700 "$scratch/run"
  # `verify --user` cannot take a root, so the user unit is checked with its program
  # swapped for one that exists; the path it names was compared above.
  sed 's|^ExecStart=.*|ExecStart=/bin/true|' "$root/usr/lib/systemd/user/graftwood-daemon.service" >"$scratch/graftwood-daemon.service"
  XDG_RUNTIME_DIR="$scratch/run" systemd-analyze verify --user "$scratch/graftwood-daemon.service" || fail "systemd rejects the daemon unit"
fi

echo "ok: two .deb and two .rpm hold what they should and nothing else"
