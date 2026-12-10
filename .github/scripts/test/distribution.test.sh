#!/usr/bin/env bash
# Tests render-distribution.sh against a real release's SHA256SUMS: the formula parses as
# Ruby (when ruby is there), the PKGBUILD parses as shell, every checksum is the release file's
# own, and a SHA256SUMS missing a file fails and writes nothing.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fail() { echo "FAIL: $1" >&2; exit 1; }
sums=.github/scripts/test/fixtures/SHA256SUMS-0.2.5
version=0.2.5
.github/scripts/render-distribution.sh "$version" "$sums" >/dev/null || fail "the script failed on a real SHA256SUMS"
formula=target/distribution/homebrew/graftwood.rb
pkgbuild=target/distribution/arch/PKGBUILD

if command -v ruby >/dev/null; then ruby -c "$formula" >/dev/null || fail "the formula is not Ruby"; fi
bash -n "$pkgbuild" || fail "the PKGBUILD is not shell"
! grep -q '@[A-Z_]*@' "$formula" "$pkgbuild" || fail "a placeholder was left in a recipe"

# Every checksum a recipe holds is the release file's, and each recipe names the right file.
sum_of() { awk -v f="$1" '$2 == f { print $1 }' "$sums"; }
has() { grep -qF -- "$2" "$1" || fail "$1 lacks: $2"; }
has "$pkgbuild" "pkgver=$version"
for target in aarch64-apple-darwin aarch64-unknown-linux-gnu x86_64-unknown-linux-gnu; do
  file="graftwood-$version-$target.tar.gz"
  has "$formula" "releases/download/v$version/$file"
  has "$formula" "sha256 \"$(sum_of "$file")\""
done
for target in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
  has "$pkgbuild" "graftwood-\$pkgver-$target.tar.gz"
  has "$pkgbuild" "'$(sum_of "graftwood-$version-$target.tar.gz")'"
done
# No checksum in a template: only placeholders.
! grep -Eq '[0-9a-f]{64}' packaging/distribution/homebrew/graftwood.rb.in packaging/distribution/arch/PKGBUILD.in \
  || fail "a template holds a literal checksum"

# A SHA256SUMS missing a needed file fails and writes nothing.
rm -rf target/distribution
scratch="$(mktemp -d)"; trap 'rm -rf "$scratch"' EXIT
grep -v 'x86_64-unknown-linux-gnu.tar.gz' "$sums" >"$scratch/SHA256SUMS"
if .github/scripts/render-distribution.sh "$version" "$scratch/SHA256SUMS" >/dev/null 2>"$scratch/err"; then
  fail "a SHA256SUMS missing a file was accepted"
fi
grep -q "no checksum for graftwood-$version-x86_64-unknown-linux-gnu.tar.gz" "$scratch/err" || fail "the error does not name the file"
[[ ! -e target/distribution ]] || fail "a failed run left output behind"
echo "ok: render-distribution.sh renders honest recipes from a release's SHA256SUMS"
