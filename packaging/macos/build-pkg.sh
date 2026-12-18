#!/bin/sh
# Build the macOS product installer from universal binaries (task 11.11).
#
# Environment:
#   TAG   release tag, vX.Y.Z or vX.Y.Z-rc.N
#   DIST  directory containing universal/ with the four binaries
#   OUT   directory to write the product package into
set -eu
: "${TAG:?set TAG to the release tag}"
: "${DIST:?set DIST to the staging directory with universal/}"
: "${OUT:?set OUT to the output directory}"

workspace=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
version=${TAG#v}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
docs="$work/docs"
mkdir -p "$docs" "$work/comps" "$OUT"
"$DIST/universal/gw" docs "$docs" >/dev/null
gzip -9n -c "$docs/gw.1" > "$docs/gw.1.gz"
for role in server cache daemon; do
    gzip -9n -c "$workspace/packaging/man/graftwood-$role.1" > "$docs/graftwood-$role.1.gz"
done

sign_binary() {
    if [ -n "${APPLE_APPLICATION_IDENTITY:-}" ]; then
        codesign --force --options runtime --timestamp \
            --sign "$APPLE_APPLICATION_IDENTITY" "$1"
    fi
}

build_component() {
    component=$1
    root=$2
    scripts=${3:-}
    if [ -n "$scripts" ]; then
        pkgbuild --quiet --root "$root" --ownership recommended --identifier "dev.graftwood.$component" \
            --version "$version" --install-location / --scripts "$scripts" \
            "$work/comps/graftwood-$component-$version.pkg"
    else
        pkgbuild --quiet --root "$root" --ownership recommended --identifier "dev.graftwood.$component" \
            --version "$version" --install-location / \
            "$work/comps/graftwood-$component-$version.pkg"
    fi
}

# Client payload.
client="$work/client"
mkdir -p "$client/usr/local/bin" "$client/usr/local/share/man/man1" \
    "$client/usr/local/share/bash-completion/completions" \
    "$client/usr/local/share/zsh/site-functions" \
    "$client/usr/local/share/fish/vendor_completions.d" \
    "$client/usr/local/share/graftwood/skills" \
    "$client/usr/local/share/doc/graftwood-client"
install -m755 "$DIST/universal/gw" "$client/usr/local/bin/gw"
sign_binary "$client/usr/local/bin/gw"
install -m644 "$docs/gw.1.gz" "$client/usr/local/share/man/man1/gw.1.gz"
install -m644 "$docs/gw.bash" "$client/usr/local/share/bash-completion/completions/gw"
install -m644 "$docs/_gw" "$client/usr/local/share/zsh/site-functions/_gw"
install -m644 "$docs/gw.fish" "$client/usr/local/share/fish/vendor_completions.d/gw.fish"
cp -R "$workspace/skills/gw" "$client/usr/local/share/graftwood/skills/gw"
install -m644 "$workspace/LICENSE" "$client/usr/local/share/doc/graftwood-client/LICENSE"
install -m644 "$workspace/packaging/debian/copyright" "$client/usr/local/share/doc/graftwood-client/copyright"
build_component client "$client"

# Server, cache and daemon payloads.
for role in server cache daemon; do
    root="$work/$role"
    mkdir -p "$root/usr/local/bin" "$root/usr/local/etc/graftwood" \
        "$root/usr/local/share/man/man1" "$root/usr/local/share/doc/graftwood-$role" \
        "$root/Library/LaunchDaemons"
    install -m755 "$DIST/universal/graftwood-$role" "$root/usr/local/bin/graftwood-$role"
    sign_binary "$root/usr/local/bin/graftwood-$role"
    install -m644 "$workspace/packaging/macos/config/$role.toml" "$root/usr/local/etc/graftwood/$role.toml.default"
    install -m644 "$workspace/packaging/launchd/dev.graftwood.$role.plist" "$root/Library/LaunchDaemons/dev.graftwood.$role.plist"
    install -m644 "$docs/graftwood-$role.1.gz" "$root/usr/local/share/man/man1/graftwood-$role.1.gz"
    install -m644 "$workspace/LICENSE" "$root/usr/local/share/doc/graftwood-$role/LICENSE"
    if [ "$role" = server ]; then
        install -m644 "$workspace/README.md" "$root/usr/local/share/doc/graftwood-server/README.md"
    fi
    mkdir -p "$work/scripts-$role"
    install -m755 "$workspace/packaging/macos/scripts/$role-preinstall" "$work/scripts-$role/preinstall"
    install -m755 "$workspace/packaging/macos/scripts/$role-postinstall" "$work/scripts-$role/postinstall"
    build_component "$role" "$root" "$work/scripts-$role"
done

# Common payload: the uninstall script.
common="$work/common"
mkdir -p "$common/usr/local/share/graftwood"
install -m755 "$workspace/packaging/macos/uninstall.sh" "$common/usr/local/share/graftwood/uninstall.sh"
build_component common "$common"

sed "s/@VERSION@/$version/g" "$workspace/packaging/macos/distribution.xml.in" > "$work/distribution.xml"
productbuild --quiet --distribution "$work/distribution.xml" --package-path "$work/comps" \
    "$OUT/Graftwood-$version.pkg"
echo "created $OUT/Graftwood-$version.pkg"
