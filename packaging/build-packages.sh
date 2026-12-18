#!/bin/sh
# Build the deb and rpm packages for one architecture (ADR 0080).
#
# Environment:
#   TAG       release tag, vX.Y.Z or vX.Y.Z-rc.N
#   ARCH      amd64 or arm64
#   DIST      directory holding the built binaries for ARCH
#   OUT       directory to write packages into
#   PACKAGERS "deb rpm" by default
set -eu
: "${TAG:?set TAG to the release tag}"
: "${ARCH:?set ARCH to amd64 or arm64}"
: "${DIST:?set DIST to the binary directory}"
: "${OUT:?set OUT to the output directory}"

workspace=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
version=${TAG#v}
case "$version" in
    *-*) version="${version%%-*}~${version#*-}" ;;
esac
case "$ARCH" in
    amd64) rpm_arch=x86_64 ;;
    arm64) rpm_arch=aarch64 ;;
    *) rpm_arch=$ARCH ;;
esac

docs=$(mktemp -d)
rendered=$(mktemp -d)
trap 'rm -rf "$docs" "$rendered"' EXIT
"$DIST/$ARCH/gw" docs "$docs" >/dev/null
gzip -9n -c "$docs/gw.1" > "$docs/gw.1.gz"
rm -f "$docs/gw.1"
for role in server cache daemon; do
    gzip -9n -c "packaging/man/graftwood-$role.1" > "$docs/graftwood-$role.1.gz"
done
if [ -n "${SOURCE_DATE_EPOCH:-}" ]; then
    date_rfc=$(date -u -d "@$SOURCE_DATE_EPOCH" -R 2>/dev/null || date -u -r "$SOURCE_DATE_EPOCH" "+%a, %d %b %Y %H:%M:%S +0000")
else
    date_rfc=$(date -u "+%a, %d %b %Y %H:%M:%S +0000")
fi
for package in graftwood-client graftwood-server graftwood-cache graftwood-daemon; do
    cat > "$docs/$package.Debian" <<CHANGELOG
$package ($version-1) unstable; urgency=medium

  * Release $TAG.

 -- graftwood maintainers <maintainers@graftwood.dev>  $date_rfc
CHANGELOG
    gzip -9n -c "$docs/$package.Debian" > "$docs/$package.Debian.gz"
    rm -f "$docs/$package.Debian"
done
mkdir -p "$OUT"

for pair in graftwood-client:client graftwood-server:server graftwood-cache:cache graftwood-daemon:daemon; do
    package=${pair%%:*}
    config=${pair##*:}
    sed -e "s|\${DIST}|$DIST|g" \
        -e "s|\${ARCH}|$ARCH|g" \
        -e "s|\${VERSION}|$version|g" \
        -e "s|\${DOCS_DIR}|$docs|g" \
        "packaging/nfpm/$config.yaml" > "$rendered/$config.yaml"
    for format in ${PACKAGERS:-deb rpm}; do
        if [ "$format" = deb ]; then
            target="$OUT/${package}_${version}-1_${ARCH}.deb"
        else
            target="$OUT/${package}-${version}-1.${rpm_arch}.rpm"
        fi
        (cd "$workspace" && nfpm package -f "$rendered/$config.yaml" -p "$format" -t "$target")
    done
done
