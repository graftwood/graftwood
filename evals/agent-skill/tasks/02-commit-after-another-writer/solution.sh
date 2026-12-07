#!/usr/bin/env bash
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
printf 'remember the milk\n' >"$WORK/copy/docs/notes.txt"
gw commit -m "Add notes" --dir "$WORK/copy" >/dev/null
