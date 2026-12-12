#!/usr/bin/env bash
# Per-file line coverage gate.
#
#   check-file-coverage.sh [MINIMUM [REPORT]]
#
# Runs the whole suite under cargo-llvm-cov, writes the JSON report to REPORT, prints a table of the
# source files under crates/, and exits 1 if any of them is covered below MINIMUM percent.
# Run it from the repository root. Needs cargo-llvm-cov and jq.
set -euo pipefail

minimum="${1:-90}"
report="${2:-coverage.json}"
root="$(pwd -P)/"

cargo llvm-cov --locked --workspace --all-targets --all-features --json --output-path "$report"

# One tab-separated record per judged file: name relative to the root, percent as the report gives it,
# covered lines, coverable lines. Only files below crates/ that have executable lines are kept.
records="$(
  jq -r --arg prefix "${root}crates/" --arg root "$root" '
    .data[].files[]
    | select((.filename | startswith($prefix)) and .summary.lines.count > 0)
    | [(.filename | ltrimstr($root)), .summary.lines.percent, .summary.lines.covered, .summary.lines.count]
    | @tsv
  ' "$report"
)"

if [[ -z "$records" ]]; then
  echo "coverage report contains no files with executable lines under crates/" >&2
  exit 1
fi

printf 'File\tLine coverage\tCovered lines\tCoverable lines\n'
while IFS=$'\t' read -r file percent covered count; do
  printf '%s\t%.2f%%\t%s\t%s\n' "$file" "$percent" "$covered" "$count"
done <<<"$records"

if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then
  {
    printf '### Per-file line coverage\n\n'
    printf '| File | Coverage | Lines |\n| --- | ---: | ---: |\n'
    while IFS=$'\t' read -r file percent covered count; do
      printf '| %s | %.2f%% | %s/%s |\n' "$file" "$percent" "$covered" "$count"
    done <<<"$records"
  } >>"$GITHUB_STEP_SUMMARY"
fi

failing=""
while IFS=$'\t' read -r file percent _ _; do
  if awk -v p="$percent" -v m="$minimum" 'BEGIN { exit !(p < m) }'; then
    failing+="${file}: ${percent}%"$'\n'
  fi
done <<<"$records"

if [[ -n "$failing" ]]; then
  {
    printf '\nFiles below %s%% line coverage:\n' "$minimum"
    printf '%s' "$failing"
  } >&2
  exit 1
fi
