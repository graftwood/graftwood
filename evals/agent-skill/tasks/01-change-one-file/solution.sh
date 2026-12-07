#!/usr/bin/env bash
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
gw clone "$WORK/api" --path services/api >/dev/null
sed -i.b 's/"hello"/"hello, world"/' "$WORK/api/services/api/handler.rs"; rm "$WORK/api/services/api/handler.rs.b"
gw commit -m "Greet the world" --dir "$WORK/api" >/dev/null
