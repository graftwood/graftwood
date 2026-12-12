#!/usr/bin/env bash
# Black-box test of check-file-coverage.sh. A stand-in `cargo` on the PATH answers `cargo llvm-cov` by
# writing a report the test composes, so the script's reading of the report, its output, and its exit
# status are checked without instrumenting a build.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/../check-file-coverage.sh"
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
fail() { echo "FAIL: $1" >&2; exit 1; }

work="$(cd "$scratch" && pwd -P)/work"
mkdir -p "$work" "$scratch/bin"

# The stand-in: records its arguments, writes the canned report to the --output-path, and exits with
# the status in FAKE_CARGO_STATUS (default 0).
cat >"$scratch/bin/cargo" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >"$FAKE_CARGO_ARGS"
while [[ $# -gt 0 ]]; do
  if [[ "$1" == "--output-path" ]]; then cp "$FAKE_REPORT" "$2"; fi
  shift
done
exit "${FAKE_CARGO_STATUS:-0}"
STUB
chmod +x "$scratch/bin/cargo"
export FAKE_CARGO_ARGS="$scratch/args" FAKE_REPORT="$scratch/report.json"

# report FILE:PERCENT:COVERED:COUNT ... writes a report in cargo-llvm-cov's JSON shape. A FILE that does
# not start with `/` is placed under the working directory.
report() {
  local entries=() spec file pct cov cnt
  for spec in "$@"; do
    IFS=: read -r file pct cov cnt <<<"$spec"
    [[ "$file" == /* ]] || file="$work/$file"
    entries+=("{\"filename\":\"$file\",\"summary\":{\"lines\":{\"count\":$cnt,\"covered\":$cov,\"percent\":$pct}}}")
  done
  local joined
  joined="$(IFS=,; echo "${entries[*]}")"
  echo "{\"data\":[{\"files\":[$joined]}]}" >"$FAKE_REPORT"
}

run() { # run ARGS... ; sets $out, $err, $status
  set +e
  (cd "$work" && PATH="$scratch/bin:$PATH" bash "$script" "$@" >"$scratch/out" 2>"$scratch/err")
  status=$?
  set -e
  out="$(cat "$scratch/out")"
  err="$(cat "$scratch/err")"
}
unset GITHUB_STEP_SUMMARY || true

# 1. Every file at or above the minimum: exit 0, a tab-separated table, cargo called with the contract flags.
report "crates/a/src/lib.rs:95.5:191:200" "crates/b/src/x.rs:90:9:10" "crates/c/src/y.rs:100:4:4"
run 90 cov.json
[[ $status -eq 0 ]] || fail "passing report exited $status: $err"
expected="$(printf 'File\tLine coverage\tCovered lines\tCoverable lines\ncrates/a/src/lib.rs\t95.50%%\t191\t200\ncrates/b/src/x.rs\t90.00%%\t9\t10\ncrates/c/src/y.rs\t100.00%%\t4\t4')"
[[ "$out" == "$expected" ]] || fail "table differs: $out"
[[ -z "$err" ]] || fail "unexpected stderr: $err"
[[ "$(cat "$FAKE_CARGO_ARGS")" == "llvm-cov --locked --workspace --all-targets --all-features --json --output-path cov.json" ]] \
  || fail "cargo arguments were: $(cat "$FAKE_CARGO_ARGS")"
[[ -f "$work/cov.json" ]] || fail "the report was not written to the named path"

# 2. Defaults: minimum 90 and report coverage.json.
run
[[ $status -eq 0 ]] || fail "defaults exited $status"
grep -q -- '--output-path coverage.json' "$FAKE_CARGO_ARGS" || fail "default report path is not coverage.json"
report "crates/a/src/lib.rs:89.9:899:1000"
run
[[ $status -eq 1 ]] || fail "89.9% passed against the default minimum of 90"

# 3. A file below the minimum: exit 1, still prints the table, names the file on stderr with the raw percent.
report "crates/a/src/lib.rs:100:10:10" "crates/b/src/low.rs:85.5:171:200"
run 90 cov.json
[[ $status -eq 1 ]] || fail "failing report exited $status"
[[ "$out" == *$'crates/b/src/low.rs\t85.50%\t171\t200'* ]] || fail "table lacks the low file"
[[ "$err" == $'\nFiles below 90% line coverage:\ncrates/b/src/low.rs: 85.5%' ]] || fail "stderr was: [$err]"

# 4. The minimum is the argument, and a file exactly at it passes.
run 85.5 cov.json
[[ $status -eq 0 ]] || fail "85.5% failed against a minimum of 85.5: $err"
run 86 cov.json
[[ $status -eq 1 ]] || fail "85.5% passed against a minimum of 86"

# 5. Only files under <cwd>/crates/ with executable lines count.
report "benchmarks/src/main.rs:10:1:10" "/elsewhere/crates/q/src/lib.rs:10:1:10" "crates/a/src/empty.rs:0:0:0" "crates/a/src/ok.rs:100:5:5"
run 90 cov.json
[[ $status -eq 0 ]] || fail "files outside crates/ or without lines were judged: $err"
[[ "$out" == *ok.rs* && "$out" != *benchmarks* && "$out" != *elsewhere* && "$out" != *empty.rs* ]] || fail "wrong files listed: $out"

# 6. Nothing to judge: exit 1 with a message on stderr and no table.
report "benchmarks/src/main.rs:10:1:10" "crates/a/src/empty.rs:0:0:0"
run 90 cov.json
[[ $status -eq 1 ]] || fail "an empty selection exited $status"
[[ "$err" == "coverage report contains no files with executable lines under crates/" ]] || fail "message was: [$err]"
[[ -z "$out" ]] || fail "a table was printed for an empty selection"

# 7. GITHUB_STEP_SUMMARY gets a markdown table, appended, also when a file fails.
report "crates/a/src/lib.rs:100:10:10" "crates/b/src/low.rs:50:1:2"
printf 'earlier\n' >"$scratch/summary"
GITHUB_STEP_SUMMARY="$scratch/summary" run 90 cov.json
[[ $status -eq 1 ]] || fail "summary run exited $status"
expected="$(printf 'earlier\n### Per-file line coverage\n\n| File | Coverage | Lines |\n| --- | ---: | ---: |\n| crates/a/src/lib.rs | 100.00%% | 10/10 |\n| crates/b/src/low.rs | 50.00%% | 1/2 |')"
[[ "$(cat "$scratch/summary")" == "$expected" ]] || fail "summary was: $(cat "$scratch/summary")"

# 8. A failing cargo stops the script before any output, with a non-zero status.
report "crates/a/src/lib.rs:100:10:10"
FAKE_CARGO_STATUS=3 run 90 cov.json
[[ $status -ne 0 && -z "$out" ]] || fail "a failed cargo run was ignored (status $status)"

echo "ok: check-file-coverage.sh reads the report, prints the table, and gates the minimum"
