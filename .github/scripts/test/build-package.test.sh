#!/usr/bin/env bash
# Tests build-package.sh on this machine's own target: the tarball has one top-level
# directory with exactly the expected files, root ownership, the commit's time, each
# binary reports the workspace version, and building twice from clean target
# directories gives the same bytes.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

fail() { echo "FAIL: $1" >&2; exit 1; }

target="$(rustc -vV | sed -n 's/^host: //p')"
version="$(cargo metadata --format-version 1 --no-deps | jq -r '.packages[] | select(.name == "graftwood") | .version')"
name="graftwood-${version}-${target}"
epoch="$(git log -1 --format=%ct)"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT

first="$(CARGO_TARGET_DIR="$scratch/target-a" .github/scripts/build-package.sh "$target" "$scratch/out-a" | tail -1)"
second="$(CARGO_TARGET_DIR="$scratch/target-b" .github/scripts/build-package.sh "$target" "$scratch/out-b" | tail -1)"
[[ "$(basename "$first")" == "$name.tar.gz" ]] || fail "the tarball is named $(basename "$first"), not $name.tar.gz"

sum() { if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }
[[ "$(sum "$first")" == "$(sum "$second")" ]] || fail "two builds from clean target directories differ"

gnu_tar=tar
[[ "$(tar --version 2>/dev/null)" == *'GNU tar'* ]] || gnu_tar=gtar

case "$target" in
  *-linux-*) kind=systemd; files="graftwood-daemon.service graftwood-server.service" ;;
  *-apple-darwin) kind=launchd; files="dev.graftwood.daemon.plist dev.graftwood.server.plist" ;;
esac
share="$name/share/graftwood/$kind/"
for file in $files; do share="$share
$name/share/graftwood/$kind/$file"; done

expected="$(cat <<EOF
$name/
$name/LICENSE
$name/README.md
$name/bin/
$name/bin/graftwood-cache
$name/bin/graftwood-daemon
$name/bin/graftwood-server
$name/bin/gw
$name/share/
$name/share/doc/
$name/share/doc/graftwood/
$name/share/doc/graftwood/THIRD-PARTY-NOTICES
$name/share/graftwood/
$share
EOF
)"
listed="$("$gnu_tar" -tzf "$first" | LC_ALL=C sort)"
[[ "$listed" == "$(LC_ALL=C sort <<<"$expected")" ]] || fail "the tarball holds:
$listed
not:
$expected"

# One top-level directory.
[[ "$("$gnu_tar" -tzf "$first" | cut -d/ -f1 | sort -u)" == "$name" ]] || fail "more than one top-level entry"

# Root-owned, numerically, and stamped with the commit time.
TZ=UTC "$gnu_tar" --numeric-owner -tvzf "$first" --full-time | while read -r _ owner _ day time _; do
  [[ "$owner" == "0/0" ]] || fail "an entry is owned by $owner"
  [[ "$day $time" == "$(date -u -d "@$epoch" '+%Y-%m-%d %H:%M:%S' 2>/dev/null || date -u -r "$epoch" '+%Y-%m-%d %H:%M:%S')" ]] || fail "an entry is stamped $day $time, not the commit's time"
done

# The binaries run and report the workspace version.
"$gnu_tar" -xzf "$first" -C "$scratch"
for bin in gw graftwood-daemon graftwood-server graftwood-cache; do
  reported="$("$scratch/$name/bin/$bin" --version)"
  [[ "$reported" == "$bin $version" ]] || fail "$bin reports '$reported', not '$bin $version'"
done

# The service files name /usr/local/bin, where the tarball says to put the binaries,
# and nothing was left unrendered.
for file in "$scratch/$name"/share/graftwood/*/*; do
  grep -q '@BINDIR@' "$file" && fail "$file still has @BINDIR@"
  grep -q '/usr/local/bin/graftwood-' "$file" || fail "$file does not name /usr/local/bin"
done
case "$target" in
  *-linux-*) [[ ! -e "$scratch/$name/share/graftwood/launchd" ]] || fail "a Linux tarball holds launchd files" ;;
  *-apple-darwin) [[ ! -e "$scratch/$name/share/graftwood/systemd" ]] || fail "a macOS tarball holds systemd files" ;;
esac

echo "ok: $name.tar.gz is reproducible and holds what it should"
