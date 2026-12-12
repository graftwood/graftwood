#!/usr/bin/env bash
# Builds the isolated tree an implementer works in (docs/plans/graftwood-apache-relicensing.md): a copy of the
# repository at HEAD with no git history, from which the files and hunks a work package replaces have been removed.
#
# usage: relicense-sandbox.sh MANIFEST OUTDIR SPEC [BRIEF]
#
# MANIFEST has one instruction per line (blank lines and lines starting with # are ignored):
#   whole PATH                 delete the file
#   holes PATH A-B [C-D ...]   delete those line ranges (1-based, inclusive, of the file at HEAD) from the file
# SPEC is copied to OUTDIR/SPEC.md and BRIEF (default: the repository's brief template) to OUTDIR/BRIEF.md.
set -euo pipefail
[[ $# -ge 3 ]] || { echo "usage: $0 MANIFEST OUTDIR SPEC [BRIEF]" >&2; exit 2; }
manifest="$1"; out="$2"; spec="$3"
brief="${4:-}"
rm -rf "$out"
mkdir -p "$out"
git archive HEAD | tar -x -C "$out"
rm -rf "$out/worktrees" "$out/target" "$out/node_modules"
while read -r kind path rest; do
  [[ -z "${kind:-}" || "$kind" == \#* ]] && continue
  case "$kind" in
    whole) rm -f "$out/$path" ;;
    holes)
      expr=""
      # delete from the bottom up so earlier line numbers stay valid
      for range in $(tr ' ' '\n' <<< "$rest" | sort -t- -k1,1 -rn); do
        expr="$expr${range%-*},${range#*-}d;"
      done
      sed -i.bak "$expr" "$out/$path" && rm -f "$out/$path.bak"
      ;;
    *) echo "unknown instruction: $kind" >&2; exit 2 ;;
  esac
done < "$manifest"
cp "$spec" "$out/SPEC.md"
if [[ -n "$brief" ]]; then cp "$brief" "$out/BRIEF.md"; fi
echo "sandbox: $out"
