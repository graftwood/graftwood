#!/usr/bin/env bash
# Measures what the static (musl) build costs against the glibc one, on this machine.
#
#   .github/scripts/bench-libc.sh [OUTFILE]
#
# `graftwood-bench` runs the server, the client, and the daemon in one process, so
# building it for each libc and running both with the same seed and run count shows
# what the C library's allocator and the rest of libc do to the whole stack, which is
# the cost a user of the static server pays. musl's allocator is slower than glibc's,
# and the server allocates a good deal. The result is information, never a gate.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

host="$(rustc -vV | sed -n 's/^host: //p')"
case "$host" in
  x86_64-*) arch=x86_64 ;;
  aarch64-*) arch=aarch64 ;;
  *) echo "bench-libc: no musl target for $host" >&2; exit 1 ;;
esac
gnu="$arch-unknown-linux-gnu"
musl="$arch-unknown-linux-musl"
out="${1:-target/benchmarks-libc.txt}"
runs="${BENCH_RUNS:-5}"
scratch="$(mktemp -d)"; trap 'rm -rf "$scratch"' EXIT

for target in "$gnu" "$musl"; do
  cargo build --release --locked --target "$target" -p graftwood-benchmarks
done

{
  echo "Static (musl) against glibc, the same benchmark with the same seed, on one machine."
  echo "Image: $(. /etc/os-release 2>/dev/null && echo "${PRETTY_NAME:-unknown}") ($(uname -m)); glibc $(ldd --version 2>&1 | head -1 | grep -Eo '[0-9]+\.[0-9]+$' || echo unknown)"
  for target in "$gnu" "$musl"; do
    echo
    echo "## $target"
    echo
    "${CARGO_TARGET_DIR:-target}/$target/release/graftwood-bench" --runs "$runs" --workdir "$scratch/$target"
  done
} | tee "$out"
echo "bench-libc: wrote $out" >&2
