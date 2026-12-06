#!/usr/bin/env bash
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
guide="$(tip_file docs/guide.md)"
grep -q 'Updated upstream.' <<<"$guide" || fail "the upstream change is gone from main"
grep -q 'Reviewed by me.' <<<"$guide" || fail "my line is not on main"
echo "PASS"
