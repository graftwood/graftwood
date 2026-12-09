#!/usr/bin/env bash
# Tests the third-party notices: they name every crate compiled into the three programs,
# the accepted licenses are the ones cargo-deny allows, and a dependency whose license is
# not accepted fails the build.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fail() { echo "FAIL: $1" >&2; exit 1; }
scratch="$(mktemp -d)"; trap 'rm -rf "$scratch"' EXIT

cargo about generate --locked -c about.toml --workspace packaging/about.hbs >"$scratch/notices"
[[ "$(wc -l <"$scratch/notices")" -gt 100 ]] || fail "the notices are nearly empty"

# Every crate the three programs link, from cargo's own tree, is named.
cargo tree --color never --locked -e normal --prefix none -p graftwood -p graftwood-server -p graftwood-daemon -p graftwood-cache \
  | sed 's/ (.*//; s/^\([^ ]*\) v\(.*\)$/\1 \2/' | grep -v '^$' | sort -u >"$scratch/crates"
[[ "$(wc -l <"$scratch/crates")" -gt 50 ]] || fail "cargo tree found too few crates"
while read -r name version; do
  grep -qF "  - $name $version" "$scratch/notices" || fail "the notices do not name $name $version"
done <"$scratch/crates"

# The accepted licenses are deny.toml's allow list, as one decision in two places.
list() { sed -n "/^$1 *= *\[/,/^\]/p" "$2" | grep -o '"[^"]*"' | sort; }
[[ "$(list accepted about.toml)" == "$(list allow deny.toml)" ]] || fail "about.toml's accepted licenses differ from deny.toml's allow list"

# A dependency under a license that is not accepted fails the build.
mkdir -p "$scratch/fixture/src" "$scratch/weird/src"
cat >"$scratch/weird/Cargo.toml" <<EOF
[package]
name = "weird"
version = "0.1.0"
edition = "2021"
license = "WTFPL"
EOF
echo "" >"$scratch/weird/src/lib.rs"
cat >"$scratch/fixture/Cargo.toml" <<EOF
[package]
name = "fixture"
version = "0.1.0"
edition = "2021"
license = "MIT"
[dependencies]
weird = { path = "../weird" }
EOF
echo "" >"$scratch/fixture/src/lib.rs"
if cargo about generate -c about.toml -m "$scratch/fixture/Cargo.toml" packaging/about.hbs >/dev/null 2>"$scratch/err"; then
  fail "a dependency under WTFPL was accepted"
fi
grep -qi 'weird\|WTFPL\|license' "$scratch/err" || fail "the failure does not name the license: $(cat "$scratch/err")"

echo "ok: the notices name every linked crate, match deny.toml, and refuse an unlisted license"
