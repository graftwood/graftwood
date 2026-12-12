#!/usr/bin/env bash
# Prints the expressive lines of FILE that were last written by AUTHOR_REGEX, as `LINE<TAB>TEXT`, the way
# authorship.sh counts them. The specifier of a relicensing work package uses it to find the hunks to replace.
#
# usage: authorship-lines.sh AUTHOR_REGEX FILE
set -euo pipefail
[[ $# -eq 2 ]] || { echo "usage: $0 AUTHOR_REGEX FILE" >&2; exit 2; }
git blame --line-porcelain -w -M -C -- "$2" | awk -v author="$1" '
  /^author / { who = substr($0, 8); next }
  /^\t/ {
    n++
    if (who !~ author) next
    line = substr($0, 2)
    if (line ~ /^[[:space:]]*$/) next
    if (line ~ /^[[:space:]]*[})\],;]+[[:space:]]*$/) next
    if (line ~ /^[[:space:]]*(pub(\([a-z]+\))?[[:space:]]+)?(use|mod|extern[[:space:]]+crate)[[:space:]]/) next
    if (line ~ /^[[:space:]]*#!?\[/) next
    if (line ~ /^[[:space:]]*import[[:space:]]/ || line ~ /^[[:space:]]*\}[[:space:]]*from[[:space:]]/) next
    if (line ~ /^[[:space:]]*"use (client|server)";?[[:space:]]*$/) next
    if (line ~ /^[[:space:]]*<\/[A-Za-z.]+>[[:space:]]*$/ || line ~ /^[[:space:]]*```[a-z]*[[:space:]]*$/) next
    printf "%d\t%s\n", n, line
  }'
