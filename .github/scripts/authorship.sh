#!/usr/bin/env bash
# Reports which lines of the tracked files were last written by one author, as `git blame` sees them
# (whitespace ignored, moved and copied lines followed). It is the gate of the relicensing plan
# (docs/plans/graftwood-apache-relicensing.md): the rewrite is done when it reports nothing.
#
# usage: authorship.sh AUTHOR_REGEX [--summary] [--all] [--ignore PATH_REGEX] [--exceptions FILE]
#
#   AUTHOR_REGEX  matched against the author's name; a commit by anyone else is not counted
#   --summary     print one line per top-level area, then the total, instead of one line per file
#   --all         count every line. By default only **expressive** lines count: blank lines, lines of only
#                 closing punctuation, `use`, `mod`, and `extern crate` declarations, and attribute lines
#                 (`#[derive(..)]`, `#![allow(..)]`) are functional, not creative, and are left out
#   --ignore RE   skip files whose path matches RE (the license text itself, lockfiles, images)
#   --exceptions FILE|DIR
#                 lines of the author that a reviewer has accepted as forced by an interface, one per line of
#                 FILE (or of every `*.tsv` in DIR) as `PATH<TAB>EXACT LINE TEXT<TAB>REASON` (lines starting with
#                 # are comments). Every
#                 line of that text in that file is left out of the count. The list is part of the evidence:
#                 each entry says why the text could not have been written differently.
#
# Prints `LINES/TOTAL<TAB>PATH` per file, most lines first, then `total LINES`. Exits 1 when any
# line is found, so it can gate a pull request, and 0 when none is.
set -euo pipefail

if [[ $# -lt 1 ]]; then
  echo "usage: $0 AUTHOR_REGEX [--summary] [--ignore PATH_REGEX]" >&2
  exit 2
fi
author="$1"
shift
summary=0
expressive=1
exceptions=""
ignore='(^|/)(Cargo\.lock|pnpm-lock\.yaml|package-lock\.json)$|\.(png|jpe?g|ico|svg|webp)$|^LICENSE$|^coverage\.json$|^worktrees/'
while [[ $# -gt 0 ]]; do
  case "$1" in
    --summary) summary=1 ;;
    --all) expressive=0 ;;
    --exceptions) exceptions="$2"; shift ;;
    --ignore) ignore="$ignore|$2"; shift ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
  shift
done

rows="$(mktemp)"
trap 'rm -f "$rows" "${merged:-}"' EXIT
if [[ -n "$exceptions" && -d "$exceptions" ]]; then
  merged="$(mktemp)"
  cat "$exceptions"/*.tsv > "$merged"
  exceptions="$merged"
fi
while IFS= read -r file; do
  [[ -f "$file" ]] || continue
  if [[ "$file" =~ $ignore ]]; then
    continue
  fi
  counts="$(git blame --line-porcelain -w -M -C -- "$file" 2>/dev/null | awk -v author="$author" -v expressive="$expressive" -v exfile="$exceptions" -v path="$file" '
    BEGIN {
      if (exfile != "") {
        while ((getline row < exfile) > 0) {
          if (row ~ /^#/ || row == "") continue
          n = split(row, part, "\t")
          if (n >= 2 && part[1] == path) skip[part[2]] = 1
        }
        close(exfile)
      }
    }
    /^author / { who = substr($0, 8); next }
    /^\t/ {
      total++
      if (who !~ author) next
      line = substr($0, 2)
      if (expressive) {
        if (line ~ /^[[:space:]]*$/) next
        if (line ~ /^[[:space:]]*[})\],;]+[[:space:]]*$/) next
        if (line ~ /^[[:space:]]*(pub(\([a-z]+\))?[[:space:]]+)?(use|mod|extern[[:space:]]+crate)[[:space:]]/) next
        if (line ~ /^[[:space:]]*#!?\[/) next
        if (line ~ /^[[:space:]]*import[[:space:]]/ || line ~ /^[[:space:]]*\}[[:space:]]*from[[:space:]]/) next
        if (line ~ /^[[:space:]]*"use (client|server)";?[[:space:]]*$/) next
        if (line ~ /^[[:space:]]*<\/[A-Za-z.]+>[[:space:]]*$/ || line ~ /^[[:space:]]*```[a-z]*[[:space:]]*$/) next
      }
      if (line in skip) next
      mine++
    }
    END { printf "%d %d\n", mine, total }')"
  mine="${counts% *}"
  total="${counts#* }"
  if [[ "$mine" -gt 0 ]]; then
    printf '%s\t%s\t%s\n' "$mine" "$total" "$file" >> "$rows"
  fi
done < <(git ls-files)

sum="$(awk -F'\t' '{s += $1} END {print s + 0}' "$rows")"
if [[ "$summary" -eq 1 ]]; then
  awk -F'\t' '{
    n = split($3, parts, "/")
    area = (n > 1) ? parts[1] : "(root)"
    if (parts[1] == "crates" && n > 2) area = "crates/" parts[2]
    lines[area] += $1; files[area]++
  } END { for (a in lines) printf "%d\t%d files\t%s\n", lines[a], files[a], a }' "$rows" | sort -rn
else
  sort -t$'\t' -k1,1 -rn "$rows" | awk -F'\t' '{printf "%s/%s\t%s\n", $1, $2, $3}'
fi
echo "total $sum"
if [[ "$sum" -gt 0 ]]; then
  exit 1
fi
