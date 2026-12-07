#!/usr/bin/env bash
# Builds the release binaries for one target and packs them into a package
# directory, then archives it. The archives are what a release attaches.
#
#   .github/scripts/build-package.sh [TARGET [OUTDIR]]
#
# TARGET is a Rust target triple (default: this machine's). OUTDIR (default
# `target/packages`) gets `graftwood-<version>-<target>.tar.gz` and the staged
# directory it was made from.
#
# The tarball is reproducible: files are sorted by name, owned by root, stamped
# with the commit's time, and gzipped without a name or time, so building the same
# commit with the same toolchain gives the same bytes. It needs GNU tar (`gtar` on
# macOS, from Homebrew's `gnu-tar`).
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"

target="${1:-$(rustc -vV | sed -n 's/^host: //p')}"
out="${2:-target/packages}"
version="$(cargo metadata --format-version 1 --no-deps \
  | jq -r '.packages[] | select(.name == "graftwood") | .version')"
name="graftwood-${version}-${target}"
epoch="${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}"
bins=(gw graftwood-daemon graftwood-server)

tar_cmd=tar
if [[ "$(tar --version 2>/dev/null)" != *'GNU tar'* ]]; then
  command -v gtar >/dev/null || { echo "build-package: GNU tar is required (brew install gnu-tar)" >&2; exit 1; }
  tar_cmd=gtar
fi

# Paths in the binaries (panic messages, debug info) name the checkout, which would
# make the bytes depend on where it is. Map them to fixed ones.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$PWD=/build --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"

cargo build --release --locked --target "$target" -p graftwood -p graftwood-server -p graftwood-daemon
release="${CARGO_TARGET_DIR:-target}/$target/release"

stage="$out/$name"
rm -rf "$stage" "$out/$name.tar.gz"
mkdir -p "$stage/bin"
for bin in "${bins[@]}"; do
  install -m 755 "$release/$bin" "$stage/bin/$bin"
done
install -m 644 LICENSE README.md "$stage/"

# Every file and directory gets a fixed mode and time, whatever the checkout had.
find "$stage" -type d -exec chmod 755 {} +
find "$stage" -type f ! -path "$stage/bin/*" -exec chmod 644 {} +
stamp="$(date -u -d "@$epoch" +%Y%m%d%H%M.%S 2>/dev/null || date -u -r "$epoch" +%Y%m%d%H%M.%S)"
find "$stage" -exec touch -h -t "$stamp" {} +

(cd "$out" && "$tar_cmd" --sort=name --owner=0 --group=0 --numeric-owner \
  --mtime="@$epoch" -cf - "$name" | gzip -n -9 >"$name.tar.gz")

echo "$out/$name.tar.gz"
