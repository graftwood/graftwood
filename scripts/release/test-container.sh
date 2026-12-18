#!/bin/sh
# Exercise the server image: non-root, read-only root, health, volume
# persistence across a restart, clean SIGTERM stop, and SQLite+FS and S3
# startups (task 11.30). Needs a container engine with docker-compatible CLI.
set -eu
image=${1:?usage: test-container.sh IMAGE}
engine=${CONTAINER:-docker}
name="gw-test-$$"
data="gw-data-$$"
s3data="gw-s3-data-$$"
s3image="ghcr.io/versity/versitygw@sha256:6c597c8e9f7aa4ea25ebc1c414349949d1b385a08eac84705e1ec2a876bb8158"
cleanup() {
    $engine rm -f "$name" "$name-s3" "$name-s3srv" >/dev/null 2>&1 || true
    $engine volume rm "$data" "$s3data" >/dev/null 2>&1 || true
}
trap cleanup EXIT
wait_healthy() {
    service=$1
    i=0
    status=starting
    while [ "$i" -lt 30 ]; do
        status=$($engine inspect --format '{{.State.Health.Status}}' "$service" 2>/dev/null || echo starting)
        [ "$status" = healthy ] && return 0
        sleep 1
        i=$((i + 1))
    done
    $engine logs "$service" || true
    echo "image did not become healthy: $status" >&2
    return 1
}

$engine volume create "$data" >/dev/null
$engine run -d --name "$name" --read-only --tmpfs /tmp \
    -p 17878:7878 -p 17879:7879 \
    -e GRAFTWOOD_TOKEN=test-token \
    -v "$data:/var/lib/graftwood" "$image" >/dev/null
wait_healthy "$name"

user=$($engine inspect --format '{{.Config.User}}' "$name")
case "$user" in 65532*) ;; *) echo "container user is '$user', expected non-root 65532" >&2; exit 1 ;; esac
curl -fsS http://127.0.0.1:17879/readyz >/dev/null
$engine run --rm -v "$data:/data:ro" debian:12 sh -c 'test -f /data/meta.db' >/dev/null

$engine stop -t 20 "$name" >/dev/null
code=$($engine inspect --format '{{.State.ExitCode}}' "$name")
[ "$code" = 0 ] || { echo "server exited with $code on SIGTERM" >&2; exit 1; }
$engine rm "$name" >/dev/null

$engine run -d --name "$name" --read-only --tmpfs /tmp \
    -p 17878:7878 -p 17879:7879 -e GRAFTWOOD_TOKEN=test-token \
    -v "$data:/var/lib/graftwood" "$image" >/dev/null
wait_healthy "$name"
$engine rm -f "$name" >/dev/null

# S3-compatible blob store.
$engine volume create "$s3data" >/dev/null
$engine run -d --name "$name-s3" -p 17070:7070 --entrypoint sh "$s3image" \
    -c 'mkdir -p /tmp/data && exec versitygw --access testkey --secret testsecret posix /tmp/data' >/dev/null
s3_ready=0
for _ in $(seq 1 30); do
    code=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:17070/ || true)
    if [ "$code" = 403 ]; then s3_ready=1; break; fi
    sleep 1
done
[ "$s3_ready" = 1 ] || { $engine logs "$name-s3" || true; echo "S3 endpoint did not start" >&2; exit 1; }
tmp=$(mktemp -d)
cat > "$tmp/server.toml" <<'TOML'
[listen]
tcp = "0.0.0.0:7878"
allow_insecure = true
[storage]
database = "/var/lib/graftwood/meta.db"
[storage.blobs]
kind = "s3"
endpoint = "http://127.0.0.1:17070"
bucket = "graftwood"
region = "us-east-1"
path_style = true
[health]
listen = "0.0.0.0:7879"
[log]
format = "json"
TOML
$engine run -d --name "$name-s3srv" --read-only --tmpfs /tmp --network host \
    -e GRAFTWOOD_TOKEN=test-token -e GRAFTWOOD_S3_ACCESS_KEY=testkey \
    -e GRAFTWOOD_S3_SECRET_KEY=testsecret \
    -v "$s3data:/var/lib/graftwood" \
    -v "$tmp/server.toml:/etc/graftwood/server.toml:ro" "$image" >/dev/null
wait_healthy "$name-s3srv"
rm -rf "$tmp"
echo "ok: container checks passed"
