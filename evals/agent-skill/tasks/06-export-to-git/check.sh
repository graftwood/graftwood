#!/usr/bin/env bash
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
[[ -d "$WORK/mirror.git" ]] || fail "no git repository at $WORK/mirror.git"
# Any branch name is fine: the agent may export to the default `graftwood/main` or name one.
want="$(git -C "$WORK/mirror.git" log --branches -1 --format=%H -- services/api/handler.rs)"
tip="$(git -C "$WORK/mirror.git" log --branches -1 --format=%H)"
[[ "$want" != "$tip" ]] || fail "the repository's tip last changed the handler; the task is meant to need a lookup"
[[ "$(tr -d '[:space:]' <"$WORK/answer.txt" 2>/dev/null)" == "$want" ]] || fail "answer.txt is not the commit that last changed handler.rs ($want)"
echo "PASS"
