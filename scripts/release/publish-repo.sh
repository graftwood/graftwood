#!/bin/sh
# Merge signed packages into an apt and dnf repository tree (task 11.18).
#
# Environment:
#   ARTIFACTS    directory with signed .deb/.rpm files and the public key
#   REPO         directory of the repository (a checkout of gh-pages)
#   GPG_KEY_ID   key in the local keyring (fingerprint) for signing metadata
#   GPG_PASSPHRASE  optional
#   CONTAINER    docker or podman (default docker)
set -eu
: "${ARTIFACTS:?set ARTIFACTS}"
: "${REPO:?set REPO}"
: "${GPG_KEY_ID:?set GPG_KEY_ID}"
container=${CONTAINER:-docker}
repo=$(CDPATH= cd -- "$REPO" && pwd)
artifacts=$(CDPATH= cd -- "$ARTIFACTS" && pwd)

mkdir -p "$repo/apt" "$repo/rpm/x86_64" "$repo/rpm/aarch64"
cp "$artifacts"/*.deb "$repo/apt/" 2>/dev/null || true
for file in "$artifacts"/*.rpm; do
    [ -e "$file" ] || continue
    case "$file" in
        *.x86_64.rpm) cp "$file" "$repo/rpm/x86_64/" ;;
        *.aarch64.rpm) cp "$file" "$repo/rpm/aarch64/" ;;
        *) echo "unknown rpm architecture: $file" >&2; exit 1 ;;
    esac
done
for key in "$artifacts"/graftwood-release-key.asc; do
    [ -f "$key" ] && cp "$key" "$repo/graftwood-release-key.asc" && cp "$key" "$repo/apt/" && cp "$key" "$repo/rpm/"
done

"$container" run --rm -v "$repo:/repo" -w /repo debian:12 \
    sh -c 'apt-get update -qq >/dev/null && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq dpkg-dev apt-utils >/dev/null && cd apt && dpkg-scanpackages --multiversion . /dev/null > Packages && gzip -9n -c Packages > Packages.gz && apt-ftparchive release . > Release'

release="$repo/apt/Release"
if [ -n "${GPG_PASSPHRASE:-}" ]; then
    printf '%s' "$GPG_PASSPHRASE" | gpg --batch --yes --pinentry-mode loopback --passphrase-fd 0 \
        --armor --clearsign --local-user "$GPG_KEY_ID" --output "$repo/apt/InRelease" "$release"
    printf '%s' "$GPG_PASSPHRASE" | gpg --batch --yes --pinentry-mode loopback --passphrase-fd 0 \
        --armor --detach-sign --local-user "$GPG_KEY_ID" --output "$repo/apt/Release.gpg" "$release"
else
    gpg --batch --yes --armor --clearsign --local-user "$GPG_KEY_ID" --output "$repo/apt/InRelease" "$release"
    gpg --batch --yes --armor --detach-sign --local-user "$GPG_KEY_ID" --output "$repo/apt/Release.gpg" "$release"
fi

"$container" run --rm -v "$repo:/repo" -w /repo fedora:40 \
    sh -c 'dnf install -y -q createrepo_c >/dev/null && createrepo_c --quiet rpm/x86_64 && createrepo_c --quiet rpm/aarch64'
for arch in x86_64 aarch64; do
    repomd="$repo/rpm/$arch/repodata/repomd.xml"
    if [ -n "${GPG_PASSPHRASE:-}" ]; then
        printf '%s' "$GPG_PASSPHRASE" | gpg --batch --yes --pinentry-mode loopback --passphrase-fd 0 \
            --armor --detach-sign --local-user "$GPG_KEY_ID" --output "$repomd.asc" "$repomd"
    else
        gpg --batch --yes --armor --detach-sign --local-user "$GPG_KEY_ID" --output "$repomd.asc" "$repomd"
    fi
done
echo "Published packages into $repo"
