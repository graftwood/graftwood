#!/usr/bin/env bash
# Shows that every task's checker fails on the untouched start and passes after the
# hand-done solution. Run it after changing a task or the commands they use.
#
#   evals/agent-skill/verify.sh [TASK...]
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
tasks=("$@")
[[ ${#tasks[@]} -gt 0 ]] || while IFS= read -r t; do tasks+=("$t"); done < <(ls "$here/tasks")
status=0
for task in "${tasks[@]}"; do
  work="$(mktemp -d)"
  "$here/setup.sh" "$work" "$task" >/dev/null
  stop() { kill "$(cat "$work/server.pid")" 2>/dev/null || true; rm -rf "$work"; }
  if WORK="$work" "$here/tasks/$task/check.sh" >/dev/null 2>&1; then
    echo "BAD   $task: the checker passes on the untouched start"
    status=1
  elif ! WORK="$work" "$here/tasks/$task/solution.sh"; then
    echo "BAD   $task: the solution script failed"
    status=1
  elif ! out="$(WORK="$work" "$here/tasks/$task/check.sh" 2>&1)"; then
    echo "BAD   $task: the checker fails on the solution: $out"
    status=1
  else
    echo "ok    $task: fails on the start, passes on the solution"
  fi
  stop
done
exit "$status"
