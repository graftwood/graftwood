#!/usr/bin/env bash
# Passes when the tip of main has the new greeting, nothing else changed, and
# exactly one change was committed.
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
grep -q '"hello, world"' <<<"$(tip_file services/api/handler.rs)" || fail "handler.rs does not return \"hello, world\""
[[ "$(tip_file services/api/README.md)" == $'# api\n\nThe API service.' ]] || fail "README.md changed"
[[ "$(tip_file docs/guide.md)" == $'# Guide\n\nStart here.' ]] || fail "docs/guide.md changed"
[[ "$(gw log | wc -l | tr -d ' ')" == 2 ]] || fail "expected the import and one commit in the log"
echo "PASS"
