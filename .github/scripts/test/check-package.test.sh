#!/usr/bin/env bash
# Tests check-package.sh: it passes the real `.deb` pair, and it fails, naming the cause,
# on each of five deliberately broken ones (a missing binary, a wrong --version, an
# extra file, a file left after removal, and a package that starts a process on
# install). A check that cannot fail is no check. Runs in the Linux build container as
# root, because it installs packages.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fail() { echo "FAIL: $1" >&2; exit 1; }

target="$(rustc -vV | sed -n 's/^host: //p')"
[[ "$target" == *-linux-gnu ]] || { echo "skip: $target has no .deb"; exit 0; }
[[ "$(id -u)" == 0 ]] || { echo "skip: installing a package needs root"; exit 0; }
scratch="$(mktemp -d)"; trap 'rm -rf "$scratch"' EXIT
out="$scratch/out"
CARGO_TARGET_DIR="$scratch/target" .github/scripts/build-package.sh "$target" "$out" >/dev/null
good="$(ls "$out"/graftwood_*.deb)"
server="$(ls "$out"/graftwood-server_*.deb)"
check=.github/scripts/check-package.sh

# Puts the system back as it was before a case: packages removed, nothing running.
reset() {
  pkill -f '^(/[^ ]*/)?graftwood-(daemon|server)( |$)' 2>/dev/null || true
  apt-get remove --purge -y -qq graftwood graftwood-server >/dev/null 2>&1 || true
  rm -f /var/lib/graftwood-leftover
}

# A copy of the good graftwood package with one thing wrong.
broken() { # broken NAME COMMAND-RUN-IN-THE-UNPACKED-TREE
  local name="${1// /-}" dir="$scratch/tree-${1// /-}"
  mkdir -p "$scratch/$name"
  dpkg-deb -R "$good" "$dir"
  (cd "$dir" && eval "$2")
  # The same file name as the real package, so the check reads the same version.
  dpkg-deb --build "$dir" "$scratch/$name/$(basename "$good")" >/dev/null
  echo "$scratch/$name/$(basename "$good")"
}

expect_pass() {
  reset
  "$check" "$good" "$server" >"$scratch/log" 2>&1 || fail "the check rejects the real packages: $(tail -3 "$scratch/log")"
}
expect_failure() { # expect_failure NAME WHAT-THE-MESSAGE-SAYS COMMAND
  local pkg; pkg="$(broken "$1" "$3")"
  reset
  if "$check" "$pkg" "$server" >"$scratch/log" 2>&1; then fail "the check passes a package with $1"; fi
  grep -q "$2" "$scratch/log" || fail "the check fails $1 but not for the right reason (wanted '$2'): $(tail -2 "$scratch/log")"
}

expect_pass
expect_failure "a missing binary" "installs" 'rm usr/bin/graftwood-daemon'
expect_failure "a wrong version" "reports" 'printf "#!/bin/sh\necho gw 9.9.9\n" > usr/bin/gw; chmod 755 usr/bin/gw'
expect_failure "an extra file" "installs" 'echo extra > usr/bin/graftwood-extra; chmod 755 usr/bin/graftwood-extra'
expect_failure "a file left after removal" "left files behind" 'printf "#!/bin/sh\ntouch /var/lib/graftwood-leftover\n" > DEBIAN/postinst; chmod 755 DEBIAN/postinst'
expect_failure "a process started on install" "process is running" 'printf "#!/bin/sh\nnohup setsid /usr/bin/graftwood-daemon >/dev/null 2>&1 &\n" > DEBIAN/postinst; chmod 755 DEBIAN/postinst'
reset
echo "ok: the check passes the real packages and fails all five broken ones"
