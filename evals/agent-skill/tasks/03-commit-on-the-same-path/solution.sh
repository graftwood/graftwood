#!/usr/bin/env bash
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
printf 'Status: stable\n' >>"$WORK/copy/services/api/README.md"
if ! gw commit -m "Mark the api stable" --dir "$WORK/copy" >/dev/null 2>&1; then
  gw clone "$WORK/fresh" >/dev/null
  printf 'Status: stable\n' >>"$WORK/fresh/services/api/README.md"
  gw commit -m "Mark the api stable" --dir "$WORK/fresh" >/dev/null
fi
