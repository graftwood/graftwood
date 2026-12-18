#!/bin/sh
# Build release binaries reproducibly. The release workflow calls this inside
# the baseline container; SOURCE_DATE_EPOCH must be the tag's commit time.
set -eu
: "${SOURCE_DATE_EPOCH:?set SOURCE_DATE_EPOCH to the tag commit time}"
if [ -z "${GRAFTWOOD_BUILD_DATE:-}" ]; then
    GRAFTWOOD_BUILD_DATE=$(date -u -d "@$SOURCE_DATE_EPOCH" +%Y-%m-%d 2>/dev/null || date -u -r "$SOURCE_DATE_EPOCH" +%Y-%m-%d)
fi
if [ -z "${GRAFTWOOD_BUILD_COMMIT:-}" ]; then
    GRAFTWOOD_BUILD_COMMIT=$(git rev-parse --short=12 HEAD)
fi
export GRAFTWOOD_BUILD_DATE GRAFTWOOD_BUILD_COMMIT
export CARGO_INCREMENTAL=0
workspace=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
cargo_home=${CARGO_HOME:-$HOME/.cargo}
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$workspace=/graftwood --remap-path-prefix=$cargo_home=/cargo"
cd "$workspace"
exec cargo build --release --locked "$@"
