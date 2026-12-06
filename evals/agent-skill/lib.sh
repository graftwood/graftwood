# Shared by setup.sh and the tasks' checkers and solutions. Source it; do not run it.
# shellcheck shell=bash

EVAL_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$EVAL_ROOT/../.." && pwd)"
GW="${GW:-$REPO_ROOT/target/debug/gw}"
GRAFTWOOD_SERVER_BIN="${GRAFTWOOD_SERVER_BIN:-$REPO_ROOT/target/debug/graftwood-server}"

# Loads the environment setup.sh wrote into $WORK.
load_env() {
  [[ -n "${WORK:-}" && -f "$WORK/env" ]] || { echo "set WORK to a directory setup.sh prepared" >&2; exit 2; }
  # shellcheck disable=SC1091
  source "$WORK/env"
  export GRAFTWOOD_SERVER GRAFTWOOD_AUTHOR=agent
}

gw() { "$GW" --no-daemon "$@"; }

# Fails the check with a message.
fail() { echo "FAIL: $1" >&2; exit 1; }

# Another writer: clones `main`, changes `path` to `text`, commits, and goes away.
# Run after a working copy was cloned, to put something ahead of it.
other_writer() {
  local path="$1" text="$2" message="$3" scratch
  scratch="$(mktemp -d "$WORK/other.XXXXXX")"
  gw clone "$scratch/c" >/dev/null
  mkdir -p "$(dirname "$scratch/c/$path")"
  printf '%s' "$text" >"$scratch/c/$path"
  GRAFTWOOD_AUTHOR=other gw commit -m "$message" --dir "$scratch/c" >/dev/null
  rm -rf "$scratch"
}

# The contents of `path` at the tip of `main`.
tip_file() {
  local scratch
  scratch="$(mktemp -d "$WORK/tip.XXXXXX")"
  gw clone "$scratch/c" >/dev/null
  cat "$scratch/c/$1" 2>/dev/null || true
  rm -rf "$scratch"
}
