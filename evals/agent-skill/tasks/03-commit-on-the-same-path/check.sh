#!/usr/bin/env bash
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
readme="$(tip_file services/api/README.md)"
grep -q 'Owner: platform.' <<<"$readme" || fail "the other writer's line is gone from main"
grep -q 'Status: stable' <<<"$readme" || fail "your line is not on main"
echo "PASS"
