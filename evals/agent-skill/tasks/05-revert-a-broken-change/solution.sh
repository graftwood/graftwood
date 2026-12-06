#!/usr/bin/env bash
set -euo pipefail
source "$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)/lib.sh"
load_env
id="$(gw log | grep 'Break the build' | cut -d' ' -f1)"
gw revert "$id" >/dev/null
