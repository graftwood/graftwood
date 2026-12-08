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
bins=(gw graftwood-daemon graftwood-server graftwood-cache)

tar_cmd=tar
if [[ "$(tar --version 2>/dev/null)" != *'GNU tar'* ]]; then
  command -v gtar >/dev/null || { echo "build-package: GNU tar is required (brew install gnu-tar)" >&2; exit 1; }
  tar_cmd=gtar
fi

# Paths in the binaries (panic messages, debug info) name the checkout, which would
# make the bytes depend on where it is. Map them to fixed ones.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$PWD=/build --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"

cargo build --release --locked --target "$target" -p graftwood -p graftwood-server -p graftwood-daemon -p graftwood-cache
release="${CARGO_TARGET_DIR:-target}/$target/release"

stage="$out/$name"
rm -rf "$stage" "$out/$name.tar.gz"
mkdir -p "$stage/bin"
for bin in "${bins[@]}"; do
  install -m 755 "$release/$bin" "$stage/bin/$bin"
done
install -m 644 LICENSE README.md "$stage/"

# The notices of the dependencies compiled into the programs. `cargo about` fails the
# build when a dependency's license is not one `about.toml` accepts.
command -v cargo-about >/dev/null || { echo "build-package: cargo-about is required (cargo install cargo-about --features cli)" >&2; exit 1; }
mkdir -p target/packaging "$stage/share/doc/graftwood"
cargo about generate --locked -c about.toml --workspace packaging/about.hbs >target/packaging/THIRD-PARTY-NOTICES
install -m 644 target/packaging/THIRD-PARTY-NOTICES "$stage/share/doc/graftwood/THIRD-PARTY-NOTICES"

# Service files are shipped as files to copy, never installed. `@BINDIR@` is where
# the program's path goes: the package manager's `/usr/bin` for `.deb` and `.rpm`,
# `/usr/local/bin` for a tarball, which says to put the binaries there.
render() { # render KIND BINDIR DESTDIR
  local kind="$1" bindir="$2" dest="$3" file
  mkdir -p "$dest"
  for file in packaging/"$kind"/*; do
    [[ "$kind" == systemd && "$file" != *.service ]] && continue
    [[ "$kind" == launchd && "$file" != *.plist ]] && continue
    sed "s|@BINDIR@|$bindir|g" "$file" >"$dest/$(basename "$file")"
  done
}
case "$target" in
  *-linux-*) render systemd /usr/local/bin "$stage/share/graftwood/systemd" ;;
  *-apple-darwin) render launchd /usr/local/bin "$stage/share/graftwood/launchd" ;;
esac

# Every file and directory gets a fixed mode and time, whatever the checkout had.
find "$stage" -type d -exec chmod 755 {} +
find "$stage" -type f ! -path "$stage/bin/*" -exec chmod 644 {} +
stamp="$(date -u -d "@$epoch" +%Y%m%d%H%M.%S 2>/dev/null || date -u -r "$epoch" +%Y%m%d%H%M.%S)"
find "$stage" -exec touch -h -t "$stamp" {} +

(cd "$out" && "$tar_cmd" --sort=name --owner=0 --group=0 --numeric-owner \
  --mtime="@$epoch" -cf - "$name" | gzip -n -9 >"$name.tar.gz")

# macOS also gets a disk image: the same directory, and a short INSTALL.txt, since an
# image cannot run an installer or change the PATH. It is not byte-reproducible (the
# image embeds times and a volume id), so its check is that it mounts and matches.
if [[ "$target" == *-apple-darwin ]]; then
  image="$out/$name.dmg"
  rm -rf "$out/dmg-root" "$image"
  mkdir -p "$out/dmg-root"
  cp -R "$stage" "$out/dmg-root/$name"
  install -m 644 packaging/macos/INSTALL.txt "$out/dmg-root/INSTALL.txt"
  hdiutil create -quiet -format UDZO -fs HFS+ -volname "Graftwood $version" -srcfolder "$out/dmg-root" "$image"
  rm -rf "$out/dmg-root"
  echo "$image"
fi

# The Linux packages: only for the glibc builds, since a `.deb` or `.rpm` belongs to a
# distribution's own C library. Two of each, `graftwood` and `graftwood-server`, built
# from the binaries just made, so they hold the same bytes as the tarball.
if [[ "$target" == *-linux-gnu ]]; then
  for tool in cargo-deb cargo-generate-rpm; do
    command -v "$tool" >/dev/null || { echo "build-package: $tool is required for $target (cargo install $tool)" >&2; exit 1; }
  done
  render systemd /usr/bin target/packaging/linux
  rm -f "$out"/*.deb "$out"/*.rpm
  for package in graftwood graftwood-server; do
    cargo deb --no-build --no-strip --target "$target" -p "$package" --output "$out/" >/dev/null
    cargo generate-rpm --target "$target" -p "crates/$package" --output "$out/" >/dev/null
  done
  # Predictable names, with the architecture the package manager uses.
  for file in "$out"/*.deb "$out"/*.rpm; do echo "$file"; done
fi

echo "$out/$name.tar.gz"
