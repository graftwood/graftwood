#!/usr/bin/env bash
# Reports which lines of the tracked files were last written by one author, as `git blame` sees them
# (whitespace ignored, moved and copied lines followed). It is the gate of the relicensing plan
# (docs/plans/graftwood-apache-relicensing.md): the rewrite is done when it reports nothing.
#
# usage: authorship.sh AUTHOR_REGEX [--summary] [--ignore PATH_REGEX]
#
#   AUTHOR_REGEX  matched against the author's name; a commit by anyone else is not counted
#   --summary     print one line per top-level area, then the total, instead of one line per file
#   --ignore RE   skip files whose path matches RE (the license text itself, lockfiles, images)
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
ignore='(^|/)(Cargo\.lock|pnpm-lock\.yaml|package-lock\.json)$|\.(png|jpe?g|ico|svg|webp)$|^LICENSE$|^coverage\.json$|^worktrees/'
while [[ $# -gt 0 ]]; do
  case "$1" in
    --summary) summary=1 ;;
    --ignore) ignore="$ignore|$2"; shift ;;
    *) echo "unknown argument $1" >&2; exit 2 ;;
  esac
  shift
done

rows="$(mktemp)"
trap 'rm -f "$rows"' EXIT
while IFS= read -r file; do
  [[ -f "$file" ]] || continue
  if [[ "$file" =~ $ignore ]]; then
    continue
  fi
  names="$(git blame --line-porcelain -w -M -C -- "$file" 2>/dev/null | sed -n 's/^author //p')"
  total="$(printf '%s\n' "$names" | grep -c '' || true)"
  mine="$(printf '%s\n' "$names" | grep -Ec -- "$author" || true)"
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
