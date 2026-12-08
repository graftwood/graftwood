#!/usr/bin/env bash
# Tests the macOS disk image and the launchd property lists. macOS only: it uses
# hdiutil and plutil. The image is mounted read-only, compared with the tarball's
# files, its programs are run from the mounted volume, and it must detach cleanly.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fail() { echo "FAIL: $1" >&2; exit 1; }

target="$(rustc -vV | sed -n 's/^host: //p')"
[[ "$target" == *-apple-darwin ]] || { echo "skip: $target has no disk image"; exit 0; }
version="$(cargo metadata --format-version 1 --no-deps | jq -r '.packages[] | select(.name == "graftwood") | .version')"
name="graftwood-${version}-${target}"
scratch="$(mktemp -d)"
mount="$scratch/mount"
cleanup() { hdiutil detach -quiet -force "$mount" 2>/dev/null || true; rm -rf "$scratch"; }
trap cleanup EXIT

# The property lists are valid, with the path rendered.
for plist in packaging/launchd/*.plist; do
  sed 's|@BINDIR@|/usr/local/bin|g' "$plist" >"$scratch/$(basename "$plist")"
  plutil -lint "$scratch/$(basename "$plist")" >/dev/null || fail "plutil rejects $plist"
done

out="$scratch/out"
CARGO_TARGET_DIR="$scratch/target" .github/scripts/build-package.sh "$target" "$out" >/dev/null
tarball="$out/$name.tar.gz"
image="$out/$name.dmg"
[[ -f "$image" ]] || fail "no disk image at $image"

tar_files="$(tar -tzf "$tarball" | sed 's|/$||' | LC_ALL=C sort)"
tar -xzf "$tarball" -C "$scratch" "$name/share/graftwood/launchd"
[[ ! -e "$scratch/$name/share/graftwood/systemd" ]] || fail "the macOS tarball holds systemd files"
grep -q '/usr/local/bin/graftwood-server' "$scratch/$name/share/graftwood/launchd/dev.graftwood.server.plist" || fail "the server plist does not name /usr/local/bin"

mkdir "$mount"
hdiutil attach -quiet -readonly -nobrowse -mountpoint "$mount" "$image" || fail "the image does not mount"
image_files="$(cd "$mount" && find . -mindepth 1 | sed 's|^\./||' | grep -v '^\.\(fseventsd\|Trashes\|Spotlight\)' | LC_ALL=C sort)"
want="$(printf '%s\nINSTALL.txt\n' "$tar_files" | LC_ALL=C sort)"
[[ "$image_files" == "$want" ]] || fail "the image holds:
$image_files
not:
$want"
[[ "$(wc -l <"$mount/INSTALL.txt" | tr -d ' ')" -lt 30 ]] || fail "INSTALL.txt is 30 lines or more"
for bin in gw graftwood-daemon graftwood-server graftwood-cache; do
  reported="$("$mount/$name/bin/$bin" --version)"
  [[ "$reported" == "$bin $version" ]] || fail "$bin on the image reports '$reported'"
done
hdiutil detach -quiet "$mount" || fail "the image does not detach cleanly"
[[ ! -e "$mount/INSTALL.txt" ]] || fail "the image is still mounted"

echo "ok: $name.dmg mounts, matches the tarball plus INSTALL.txt, runs, and detaches"
