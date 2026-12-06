#!/usr/bin/env bash
# Starts a scratch graftwood-server, seeds a repository, and prepares one task.
#
#   evals/agent-skill/setup.sh WORKDIR TASK
#
# WORKDIR is created. It gets an `env` file (source it, or run the task's check.sh
# with WORK=WORKDIR), the server's log, and whatever the task starts from. Stop the
# server with `kill $(cat WORKDIR/server.pid)`.
#
# Needs `gw` and `graftwood-server` built: `cargo build -p graftwood -p graftwood-server`.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=lib.sh
source "$here/lib.sh"

work="${1:?usage: setup.sh WORKDIR TASK}"
task="${2:?usage: setup.sh WORKDIR TASK}"
[[ -d "$here/tasks/$task" ]] || { echo "no task $task; tasks: $(ls "$here/tasks" | tr '\n' ' ')" >&2; exit 2; }
[[ -x "$GW" && -x "$GRAFTWOOD_SERVER_BIN" ]] || { echo "build gw and graftwood-server first" >&2; exit 2; }
mkdir -p "$work"
work="$(cd "$work" && pwd)"

"$GRAFTWOOD_SERVER_BIN" --listen 127.0.0.1:0 >"$work/server.log" 2>&1 &
echo $! >"$work/server.pid"
for _ in $(seq 100); do
  url="$(sed -n 's/^graftwood-server listening on //p' "$work/server.log" | head -1)"
  [[ -n "$url" ]] && break
  sleep 0.1
done
[[ -n "${url:-}" ]] || { echo "the server did not start; see $work/server.log" >&2; exit 1; }
printf 'export WORK=%q\nexport GRAFTWOOD_SERVER=%q\n' "$work" "$url" >"$work/env"
export WORK="$work"
load_env

# The repository every task starts from.
seed="$work/seed"
mkdir -p "$seed/services/api" "$seed/services/web" "$seed/docs"
printf 'fn greeting() -> &'"'"'static str {\n    "hello"\n}\n' >"$seed/services/api/handler.rs"
printf '# api\n\nThe API service.\n' >"$seed/services/api/README.md"
printf 'build: ok\n' >"$seed/services/api/build.txt"
printf '<h1>web</h1>\n' >"$seed/services/web/index.html"
printf '# Guide\n\nStart here.\n' >"$seed/docs/guide.md"
gw import "$seed" --message "initial import" >/dev/null
rm -rf "$seed"

# Then the task's own starting point, and its prompt with the paths filled in.
# shellcheck source=/dev/null
source "$here/tasks/$task/start.sh"
sed "s|\$WORK|$work|g" "$here/tasks/$task/prompt.md" >"$work/prompt.md"
echo "ready: read $work/prompt.md; check with WORK=$work $here/tasks/$task/check.sh"
