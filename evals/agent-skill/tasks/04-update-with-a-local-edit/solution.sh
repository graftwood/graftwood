#!/usr/bin/env bash
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
gw clone "$WORK/fresh" >/dev/null
printf 'Reviewed by me.\n' >>"$WORK/fresh/docs/guide.md"
gw commit -m "Review the guide" --dir "$WORK/fresh" >/dev/null
