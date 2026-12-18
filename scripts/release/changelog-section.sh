#!/bin/sh
# Print the section of CHANGELOG.md for a release tag (task 11.15).
set -eu
tag=${1:?usage: changelog-section.sh TAG [FILE]}
file=${2:-CHANGELOG.md}
version=${tag#v}
[ -f "$file" ] || { echo "missing $file" >&2; exit 1; }
section=$(awk -v version="$version" '
    /^## \[/ {
        if (found) { exit }
        if (index($0, "[" version "]") > 0) { found = 1; print; next }
    }
    found { print }
' "$file")
if [ -z "$section" ]; then
    echo "CHANGELOG.md has no section for [$version]" >&2
    exit 1
fi
printf '%s\n' "$section"
