#!/usr/bin/env bash
# Runs one task with Claude Code, with or without the skill, and prints PASS or FAIL.
#
#   evals/agent-skill/run-claude.sh TASK with|without [MAX_TURNS]
#
# The agent works in a scratch directory with `gw` on its PATH and the server's
# address in its environment. "with" installs the skill the way a project would,
# with `gw skill install`; "without" leaves the directory bare. Both let the agent
# run shell commands and edit files, and nothing else.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$here/lib.sh"

task="${1:?usage: run-claude.sh TASK with|without [MAX_TURNS]}"
mode="${2:?usage: run-claude.sh TASK with|without [MAX_TURNS]}"
turns="${3:-30}"
[[ "$mode" == with || "$mode" == without ]] || { echo "second argument is with or without" >&2; exit 2; }

work="$(mktemp -d)"
"$here/setup.sh" "$work" "$task" >/dev/null
trap 'kill "$(cat "$work/server.pid")" 2>/dev/null || true' EXIT
export WORK="$work"
load_env

mkdir -p "$work/bin" "$work/agent"
ln -s "$GW" "$work/bin/gw"
if [[ "$mode" == with ]]; then
  "$GW" skill install --dir "$work/agent/.claude/skills" >/dev/null
fi

log="$work/agent.log"
(
  cd "$work/agent"
  PATH="$work/bin:$PATH" claude -p "$(cat "$work/prompt.md")" \
    --max-turns "$turns" --allowedTools "Bash Read Write Edit" \
    --add-dir "$work" --output-format text >"$log" 2>&1
) || true

if WORK="$work" "$here/tasks/$task/check.sh" >"$work/check.log" 2>&1; then
  echo "PASS $task $mode"
else
  echo "FAIL $task $mode: $(tail -1 "$work/check.log")"
fi
