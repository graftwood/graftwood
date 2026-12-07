#!/usr/bin/env bash
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
[[ "$(tip_file services/api/build.txt)" == "build: ok" ]] || fail "the build file is not restored"
[[ "$(tip_file services/web/index.html)" == "<h1>web, updated</h1>" ]] || fail "the later web change was lost"
[[ "$(gw log | wc -l | tr -d ' ')" == 4 ]] || fail "expected the import, two changes, and one revert in the log"
echo "PASS"
