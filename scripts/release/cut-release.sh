#!/bin/sh
# Validate and cut a release tag (task 11.23). The release workflow runs when
# the tag is pushed; --dry-run only checks the tree, changelog and tag.
set -eu
tag=${1:?usage: cut-release.sh vX.Y.Z [--dry-run]}
dry=0
if [ "${2:-}" = "--dry-run" ]; then dry=1; fi
case "$tag" in
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "tag must look like vX.Y.Z or vX.Y.Z-rc.N" >&2; exit 1 ;;
esac
if [ -n "$(git status --porcelain)" ]; then
    echo "the working tree is not clean" >&2
    exit 1
fi
scripts/release/changelog-section.sh "$tag" >/dev/null
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null 2>&1; then
    echo "tag $tag already exists" >&2
    exit 1
fi
if [ "$dry" = 1 ]; then
    echo "dry run: would create and push signed tag $tag"
    scripts/release/changelog-section.sh "$tag" | head -1
    exit 0
fi
git tag -s "$tag" -m "graftwood ${tag#v}"
git push origin "$tag"
echo "pushed $tag; approve the release environment deployments"
