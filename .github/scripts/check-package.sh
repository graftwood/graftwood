#!/usr/bin/env bash
# Installs a package on a clean system of its kind and uses it the way a person would:
# the files are exactly the expected ones, each program reports the release version,
# nothing is running or listening after the install, a packaged server serves an
# import, a clone, an edit, a commit, and a second clone, with and without the packaged
# daemon in front, and removing the package leaves nothing behind.
#
#   .github/scripts/check-package.sh PACKAGE...
#
# PACKAGE... are the files of one kind: the two `.deb`, the two `.rpm`, one glibc or
# musl `.tar.gz`, or one `.dmg`. Linux packages are installed in a container
# (`debian:stable`, `fedora:latest`, `alpine:latest`; `CONTAINER=podman` to use podman) unless
# this already is a container, in which case it installs here. macOS packages are
# unpacked or mounted on this machine. It exits non-zero, naming the cause, on the
# first thing that is wrong.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fail() { echo "check-package: $1" >&2; exit 1; }

[[ $# -ge 1 ]] || fail "usage: check-package.sh PACKAGE..."
first="$1"
version="$(basename "$first" | { grep -Eo '[0-9]+\.[0-9]+\.[0-9]+' || true; } | head -1)"
[[ -n "$version" ]] || fail "cannot read a version from $(basename "$first")"
case "$first" in
  *.deb) kind=deb; image=debian:stable ;;
  *.rpm) kind=rpm; image=fedora:latest ;;
  *.dmg) kind=dmg ;;
  *-apple-darwin.tar.gz) kind=tar ;;  # on this Mac, in a fresh directory
  *-linux-musl.tar.gz) kind=musl; image=alpine:latest ;;
  *.tar.gz) kind=tar; image=debian:stable ;;
  *) fail "do not know what kind of package $first is" ;;
esac

# Linux packages go to a container of their kind, which runs this same script.
if [[ -n "${image:-}" && ! -e /.dockerenv && ! -e /run/.containerenv ]]; then
  runtime="${CONTAINER:-docker}"
  dir="$(cd "$(dirname "$first")" && pwd)"
  names=(); for p in "$@"; do names+=("/pkg/$(basename "$p")"); done
  prepare=true; [[ "$kind" == musl ]] && prepare="apk add --no-cache bash >/dev/null"
  "$runtime" run --rm -v "$dir":/pkg:ro -v "$here":/scripts:ro "$image" \
    sh -c "$prepare; exec bash /scripts/check-package.sh ${names[*]}"
  if [[ "$kind" == musl ]]; then
    # A static program needs nothing: run it in a container that holds nothing else.
    tar -cT /dev/null | "$runtime" import - graftwood-empty >/dev/null
    scratch="$(mktemp -d)"; tar -xzf "$first" -C "$scratch"
    for bin in gw graftwood-daemon graftwood-server graftwood-cache; do
      "$runtime" run --rm -v "$scratch":/p:ro --entrypoint "/p/$(ls "$scratch")/bin/$bin" graftwood-empty --version >/dev/null \
        || fail "$bin does not run in a container with nothing in it"
    done
    rm -rf "$scratch"
  fi
  exit 0
fi

work="$(mktemp -d)"; pids=(); mounted=""
cleanup() {
  for pid in "${pids[@]:-}"; do [[ -n "$pid" ]] && kill "$pid" 2>/dev/null || true; done
  [[ -n "$mounted" ]] && hdiutil detach -quiet -force "$mounted" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT
sorted() { LC_ALL=C sort; }
export DEBIAN_FRONTEND=noninteractive

# What the package must contain, one path per line, for each kind.
expected_deb_rpm='/usr/bin/gw
/usr/bin/graftwood-daemon
/usr/bin/graftwood-server
/usr/bin/graftwood-cache
/usr/lib/systemd/user/graftwood-daemon.service
/usr/lib/systemd/system/graftwood-server.service'
tar_files() { # prefix
  printf '%s\n' "$1/LICENSE" "$1/README.md" "$1/bin/gw" "$1/bin/graftwood-daemon" "$1/bin/graftwood-server" "$1/bin/graftwood-cache"
}

# `installed` is what the install put on disk, for the leftover check after removal.
case "$kind" in
  deb)
    apt-get update -qq >/dev/null; apt-get install -y -qq --no-install-recommends "$@" >/dev/null || fail "the .deb does not install"
    installed="$(for p in "$@"; do dpkg-deb -f "$p" Package; done | sort -u | xargs dpkg -L | while read -r f; do if [[ -f "$f" ]]; then echo "$f"; fi; done | grep -v '^/usr/share/doc' | sorted)"
    bin=/usr/bin ;;
  rpm)
    dnf install -y -q "$@" >/dev/null 2>&1 || fail "the .rpm does not install"
    installed="$(for p in "$@"; do rpm -qp --qf '%{NAME}\n' "$p"; done | sort -u | xargs rpm -ql | grep -v '^/usr/share/licenses' | sorted)"
    bin=/usr/bin ;;
  tar|musl)
    tar -xzf "$first" -C "$work"; dir="$(ls "$work")"
    installed="$(cd "$work" && find "$dir" -type f | grep -v "/share/" | sorted)"
    bin="$work/$dir/bin" ;;
  dmg)
    mounted="$work/mount"; mkdir "$mounted"
    hdiutil attach -quiet -readonly -nobrowse -mountpoint "$mounted" "$first" || fail "the image does not mount"
    dir="$(basename "$(find "$mounted" -maxdepth 1 -name 'graftwood-*' | head -1)")"
    installed="$(cd "$mounted" && find "$dir" -type f | grep -v "/share/" | sorted)"
    bin="$mounted/$dir/bin" ;;
esac

# The files are the expected ones.
case "$kind" in
  deb|rpm)
    want="$(sorted <<<"$expected_deb_rpm")"
    got="$(grep -v '^/usr/share' <<<"$installed" | sorted)"
    [[ "$got" == "$want" ]] || fail "the package installs:
$got
instead of:
$want" ;;
  *)
    want="$(tar_files "$dir" | sorted)"
    [[ "$installed" == "$want" ]] || fail "the package holds:
$installed
instead of:
$want" ;;
esac

for program in gw graftwood-daemon graftwood-server graftwood-cache; do
  reported="$("$bin/$program" --version)" || fail "$program does not run"
  [[ "$reported" == "$program $version" ]] || fail "$program reports '$reported', not '$program $version'"
done

# Installing started nothing and opened nothing.
if pgrep -f '^(/[^ ]*/)?graftwood-(server|daemon|cache)( |$)' >/dev/null 2>&1; then fail "a graftwood process is running right after the install"; fi
if (exec 3<>/dev/tcp/127.0.0.1/7878) 2>/dev/null; then fail "something is listening on 7878 right after the install"; fi

# Use it: a server from the package, and a client, with and without the daemon.
export PATH="$bin:$PATH"
port="$(python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])' 2>/dev/null || echo $((20000 + RANDOM % 20000)))"
graftwood-server --listen "127.0.0.1:$port" --data-dir "$work/data" >"$work/server.log" 2>&1 & pids+=($!)
server="http://127.0.0.1:$port"
for _ in $(seq 50); do (exec 3<>"/dev/tcp/127.0.0.1/$port") 2>/dev/null && break; sleep 0.1; done
mkdir -p "$work/tree/src"; printf 'one\n' >"$work/tree/src/a.txt"; printf 'top\n' >"$work/tree/b.txt"
snapshot() { (cd "$1" && find . -name .gw -prune -o -type f -print | sorted | xargs cksum); }
exercise() { # exercise NAME [gw options]: the first call imports, the later ones use what it made
  local name="$1"; shift
  if [[ "$name" == direct ]]; then
    cp -R "$work/tree" "$work/imported"  # importing turns a directory into a working copy
    gw "$@" --server "$server" import "$work/imported" >/dev/null || fail "gw import failed"
  fi
  gw "$@" --server "$server" clone "$work/$name-one" >/dev/null || fail "gw clone failed ($name)"
  printf 'edited by %s\n' "$name" >>"$work/$name-one/src/a.txt"
  gw "$@" commit -m "edit by $name" --dir "$work/$name-one" >/dev/null || fail "gw commit failed ($name)"
  [[ -z "$(gw "$@" status --dir "$work/$name-one")" ]] || fail "the working copy is not clean after the commit ($name)"
  gw "$@" --server "$server" clone "$work/$name-two" >/dev/null || fail "the second clone failed ($name)"
  [[ "$(snapshot "$work/$name-one")" == "$(snapshot "$work/$name-two")" ]] || fail "the second clone differs from the committed copy ($name)"
}
exercise direct --no-daemon
socket="$work/daemon.sock"
graftwood-daemon --socket "$socket" --upstream "$server" --store "$work/store" >"$work/daemon.log" 2>&1 & pids+=($!)
for _ in $(seq 50); do [[ -S "$socket" ]] && break; sleep 0.1; done
[[ -S "$socket" ]] || fail "the daemon did not start"
exercise throughdaemon --daemon "$socket"
# A cache between a second daemon and the server: it answers objects, and a clone through it
# is the same tree.
cport=$((port + 1))
graftwood-cache --upstream "$server" --listen "127.0.0.1:$cport" >"$work/cache.log" 2>&1 & pids+=($!)
for _ in $(seq 50); do (exec 3<>"/dev/tcp/127.0.0.1/$cport") 2>/dev/null && break; sleep 0.1; done
csocket="$work/cached.sock"
graftwood-daemon --socket "$csocket" --upstream "$server" --cache "http://127.0.0.1:$cport" --store "$work/cstore" >"$work/cdaemon.log" 2>&1 & pids+=($!)
for _ in $(seq 50); do [[ -S "$csocket" ]] && break; sleep 0.1; done
[[ -S "$csocket" ]] || fail "the daemon in front of a cache did not start"
gw --daemon "$csocket" --server "$server" clone "$work/cached" >/dev/null || fail "gw clone through a cache failed"
[[ "$(snapshot "$work/cached")" == "$(snapshot "$work/throughdaemon-two")" ]] || fail "the clone through a cache differs from the committed copy"
for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done; pids=(); sleep 0.3

# Removing the package leaves nothing behind.
case "$kind" in
  deb)
    mapfile -t names < <(for p in "$@"; do dpkg-deb -f "$p" Package; done | sort -u)
    apt-get remove --purge -y -qq "${names[@]}" >/dev/null ;;
  rpm)
    mapfile -t names < <(for p in "$@"; do rpm -qp --qf '%{NAME}\n' "$p"; done | sort -u)
    dnf remove -y -q "${names[@]}" >/dev/null 2>&1 ;;
esac
if [[ "$kind" == deb || "$kind" == rpm ]]; then
  while read -r file; do [[ -e "$file" ]] && fail "removing the package left $file"; done <<<"$installed"
  # Any file named for the project that is still on the disk was left by the package. (An
  # empty directory can remain after an .rpm is removed: cargo-generate-rpm does not
  # make a package own the directories it creates.)
  left="$(find / -xdev -type f -name '*graftwood*' -not -path '/proc/*' -not -path '/pkg/*' -not -path '/scripts/*' -not -path "$work/*" -not -path '/tmp/*' -not -path '/var/lib/dpkg/*' -not -path '/var/lib/rpm/*' -not -path '/var/cache/*' -not -path '/var/log/*' 2>/dev/null || true)"
  [[ -z "$left" ]] || fail "removing the package left files behind: $left"
fi

echo "check-package: ok ($kind, version $version)"
