#!/usr/bin/env bash
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
gw git export "$WORK/mirror.git" --init >/dev/null
git -C "$WORK/mirror.git" log -1 --format=%H graftwood/main -- services/api/handler.rs >"$WORK/answer.txt"
