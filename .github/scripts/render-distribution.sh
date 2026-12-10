#!/usr/bin/env bash
# Renders the package-manager recipes for a release from its SHA256SUMS, under
# target/distribution/. Nothing is published.
#
#   .github/scripts/render-distribution.sh VERSION [SHA256SUMS]
#
# VERSION is the release's version without the `v`. Without a SHA256SUMS file the one attached to
# release v VERSION is downloaded. Every checksum in a recipe is that file's line for the release
# file the recipe names; a file missing from it fails the script before anything is written.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
version="${1:?usage: render-distribution.sh VERSION [SHA256SUMS]}"
sums="${2:-}"
out="target/distribution"

if [[ -z "$sums" ]]; then
  scratch="$(mktemp -d)"; trap 'rm -rf "$scratch"' EXIT
  gh release download "v$version" --repo graftwood/graftwood -p SHA256SUMS -D "$scratch"
  sums="$scratch/SHA256SUMS"
fi
[[ -f "$sums" ]] || { echo "render-distribution: no such file: $sums" >&2; exit 1; }

# The release file each placeholder stands for.
targets=(aarch64-apple-darwin aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu)
declare -a substitutions=("-e" "s|@VERSION@|$version|g")
for target in "${targets[@]}"; do
  file="graftwood-$version-$target.tar.gz"
  sum="$(awk -v f="$file" '$2 == f { print $1 }' "$sums")"
  if [[ ! "$sum" =~ ^[0-9a-f]{64}$ ]]; then
    echo "render-distribution: $sums has no checksum for $file" >&2
    exit 1
  fi
  placeholder="$(echo "$target" | tr 'a-z-' 'A-Z_')"
  substitutions+=("-e" "s|@SHA_${placeholder}@|$sum|g")
done

rm -rf "$out"
mkdir -p "$out/homebrew" "$out/arch"
sed "${substitutions[@]}" packaging/distribution/homebrew/graftwood.rb.in >"$out/homebrew/graftwood.rb"
sed "${substitutions[@]}" packaging/distribution/arch/PKGBUILD.in >"$out/arch/PKGBUILD"
echo "render-distribution: wrote $out for $version"
