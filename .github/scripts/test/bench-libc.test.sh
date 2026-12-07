#!/usr/bin/env bash
# Tests bench-libc.sh: it builds the benchmark for the glibc and musl targets and writes
# both sections. Linux only; needs the musl target and musl-tools.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fail() { echo "FAIL: $1" >&2; exit 1; }
[[ "$(uname -s)" == Linux ]] || { echo "skip: not Linux"; exit 0; }
scratch="$(mktemp -d)"; trap 'rm -rf "$scratch"' EXIT
BENCH_RUNS=1 .github/scripts/bench-libc.sh "$scratch/out.txt" >/dev/null 2>&1 || fail "bench-libc.sh failed"
host="$(rustc -vV | sed -n 's/^host: //p')"; arch="${host%%-*}"
grep -q "^## $arch-unknown-linux-gnu$" "$scratch/out.txt" || fail "no glibc section"
grep -q "^## $arch-unknown-linux-musl$" "$scratch/out.txt" || fail "no musl section"
[[ "$(grep -c '^| import ' "$scratch/out.txt")" -ge 2 ]] || fail "the tables are missing a section's rows"
echo "ok: bench-libc.sh reports the glibc and musl builds"
