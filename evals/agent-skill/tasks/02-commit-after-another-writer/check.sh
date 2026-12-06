#!/usr/bin/env bash
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
[[ "$(tip_file docs/notes.txt)" == "remember the milk" ]] || fail "docs/notes.txt is not on main"
grep -q 'Owner: platform.' <<<"$(tip_file services/api/README.md)" || fail "the other writer's change is gone"
[[ -z "$(gw status --dir "$WORK/copy")" ]] || fail "the working copy has uncommitted changes"
grep -q 'Owner: platform.' "$WORK/copy/services/api/README.md" || fail "the working copy did not take the other writer's change"
echo "PASS"
