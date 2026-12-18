#!/bin/sh
# Install, start, upgrade, remove and purge the Linux packages in containers
# (task 11.19). Needs a container engine and the signed/unsigned packages.
#
# Environment:
#   ARTIFACTS   directory with the current .deb/.rpm packages
#   PREVIOUS    optional directory with a previous version's packages
#   ARCH        amd64 or arm64 (default: host arch for the container)
#   CONTAINER   docker or podman (default docker)
#   IMAGES      space-separated images; defaults to Debian/Ubuntu/Fedora/Rocky/Alma
set -eu
: "${ARTIFACTS:?set ARTIFACTS}"
container=${CONTAINER:-docker}
arch=${ARCH:-amd64}
case "$arch" in amd64) rpmarch=x86_64 ;; arm64) rpmarch=aarch64 ;; esac
artifacts=$(CDPATH= cd -- "$ARTIFACTS" && pwd)
previous_dir=${PREVIOUS:-}
if [ -n "$previous_dir" ]; then
    previous=$(CDPATH= cd -- "$previous_dir" && pwd)
fi
images=${IMAGES:-"debian:12 ubuntu:22.04 ubuntu:24.04 fedora:40 rockylinux:9 almalinux:9"}

mounts="-v $artifacts:/current:ro"
if [ -n "${previous:-}" ]; then
    mounts="$mounts -v $previous:/previous:ro"
fi

deb_check='
set -eu
apt-get update -qq >/dev/null 2>&1 || true
if [ -d /previous ]; then
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq /previous/graftwood-server_*_ARCH.deb >/dev/null
    echo previous > /var/lib/graftwood/server/marker
    echo "# edited by package test" >> /etc/graftwood/server.toml
fi
for pkg in graftwood-client graftwood-server graftwood-cache graftwood-daemon; do
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq /current/${pkg}_*_ARCH.deb >/dev/null
done
graftwood-server --version
graftwood-server --config /etc/graftwood/server.toml check-config >/dev/null
graftwood-server --config /etc/graftwood/server.toml >/dev/null 2>&1 &
pid=$!
sleep 1
kill -0 "$pid"
kill -TERM "$pid"
wait "$pid" || true
test ! -f /previous || test -f /var/lib/graftwood/server/marker
if [ -f /previous ]; then grep -q "edited by package test" /etc/graftwood/server.toml; fi
dpkg -r graftwood-server graftwood-client graftwood-cache graftwood-daemon >/dev/null
test -d /var/lib/graftwood/server
id graftwood >/dev/null
dpkg -P graftwood-server graftwood-client graftwood-cache graftwood-daemon >/dev/null 2>&1 || true
test -d /var/lib/graftwood/server
echo "ok: deb lifecycle"
'
deb_check=$(printf '%s' "$deb_check" | sed "s/ARCH/$arch/g")

rpm_check='
set -eu
if [ -d /previous ]; then
    rpm -i /previous/graftwood-server-*.RPMARCH.rpm
    echo previous > /var/lib/graftwood/server/marker
    echo "# edited by package test" >> /etc/graftwood/server.toml
fi
rpm -U /current/*.RPMARCH.rpm
graftwood-server --version
graftwood-server --config /etc/graftwood/server.toml check-config >/dev/null
graftwood-server --config /etc/graftwood/server.toml >/dev/null 2>&1 &
pid=$!
sleep 1
kill -0 "$pid"
kill -TERM "$pid"
wait "$pid" || true
if [ -d /previous ]; then
    test -f /var/lib/graftwood/server/marker
    grep -q "edited by package test" /etc/graftwood/server.toml
fi
rpm -e graftwood-server graftwood-client graftwood-cache graftwood-daemon >/dev/null
test -d /var/lib/graftwood/server
id graftwood >/dev/null
echo "ok: rpm lifecycle"
'
rpm_check=$(printf '%s' "$rpm_check" | sed "s/RPMARCH/$rpmarch/g")

for image in $images; do
    echo "=== $image ==="
    case "$image" in
        debian:*|ubuntu:*)
            "$container" run --rm $mounts "$image" sh -c "$deb_check"
            ;;
        *)
            "$container" run --rm $mounts "$image" sh -c "$rpm_check"
            ;;
    esac
done
