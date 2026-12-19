#!/bin/sh
# Build plain release tarballs from the staged binaries (task 11.24).
#
# Environment:
#   TAG    release tag
#   DIST   staging directory with amd64/, arm64/ (Linux) and universal/ (macOS)
#   OUT    output directory
set -eu
: "${TAG:?set TAG}"
: "${DIST:?set DIST}"
: "${OUT:?set OUT}"
workspace=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
version=${TAG#v}
mkdir -p "$OUT"
docs=$(mktemp -d)
trap 'rm -rf "$docs"' EXIT
# Use the host architecture's gw for the man page and completions.
host_gw=""
for candidate in "$DIST/amd64/gw" "$DIST/arm64/gw" "$DIST/universal/gw"; do
    if [ -x "$candidate" ] && "$candidate" --version >/dev/null 2>&1; then
        host_gw=$candidate
        break
    fi
done
if [ -n "$host_gw" ]; then
    "$host_gw" docs "$docs" >/dev/null
    gzip -9n -c "$docs/gw.1" > "$docs/gw.1.gz"
    for role in server cache daemon; do
        gzip -9n -c "$workspace/packaging/man/graftwood-$role.1" > "$docs/graftwood-$role.1.gz"
    done
fi

stage_tarball() {
    arch=$1
    dir=$2
    platform=$3
    stage=$(mktemp -d)
    mkdir -p "$stage/bin" "$stage/share/man/man1" "$stage/share/bash-completion/completions" \
        "$stage/share/zsh/site-functions" "$stage/share/fish/vendor_completions.d" \
        "$stage/etc/graftwood" "$stage/systemd" "$stage/launchd"
    for bin in gw graftwood-server graftwood-cache graftwood-daemon; do
        install -m755 "$dir/$bin" "$stage/bin/$bin"
    done
    install -m644 "$workspace/LICENSE" "$stage/LICENSE"
    for man in "$docs"/*.1.gz; do
        [ -f "$man" ] && install -m644 "$man" "$stage/share/man/man1/$(basename "$man")"
    done
    if [ -d "$docs" ]; then
        [ -f "$docs/gw.bash" ] && install -m644 "$docs/gw.bash" "$stage/share/bash-completion/completions/gw"
        [ -f "$docs/_gw" ] && install -m644 "$docs/_gw" "$stage/share/zsh/site-functions/_gw"
        [ -f "$docs/gw.fish" ] && install -m644 "$docs/gw.fish" "$stage/share/fish/vendor_completions.d/gw.fish"
    fi
    for role in server cache daemon; do
        if [ "$platform" = macos ]; then
            install -m644 "$workspace/packaging/macos/config/$role.toml" "$stage/etc/graftwood/$role.toml"
            install -m644 "$workspace/packaging/launchd/dev.graftwood.$role.plist" "$stage/launchd/dev.graftwood.$role.plist"
        else
            install -m644 "$workspace/packaging/config/$role.toml" "$stage/etc/graftwood/$role.toml"
            install -m644 "$workspace/packaging/systemd/graftwood-$role.service" "$stage/systemd/graftwood-$role.service"
        fi
    done
    if [ "$platform" = linux ]; then
        install -m644 "$workspace/packaging/systemd/graftwood-backup.service" "$stage/systemd/graftwood-backup.service"
        install -m644 "$workspace/packaging/systemd/graftwood-backup.timer" "$stage/systemd/graftwood-backup.timer"
        install -m644 "$workspace/packaging/systemd/graftwood-maintenance.service" "$stage/systemd/graftwood-maintenance.service"
        install -m644 "$workspace/packaging/systemd/graftwood-maintenance.timer" "$stage/systemd/graftwood-maintenance.timer"
    fi
    out="$(CDPATH= cd -- "$OUT" && pwd)/graftwood-$version-$platform-$arch.tar.gz"
    (cd "$stage" && find . -type f | LC_ALL=C sort | tar -czf "$out" -T -)
    rm -rf "$stage"
    echo "created $out"
}
# if, not "test && command": a missing directory must not become the exit status.
if [ -d "$DIST/amd64" ]; then stage_tarball amd64 "$DIST/amd64" linux; fi
if [ -d "$DIST/arm64" ]; then stage_tarball arm64 "$DIST/arm64" linux; fi
if [ -d "$DIST/universal" ]; then stage_tarball universal "$DIST/universal" macos; fi
