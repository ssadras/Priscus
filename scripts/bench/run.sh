#!/usr/bin/env bash
# Server benchmark (implementation plan 6.6): 50 hosts x 400 packages, every dashboard GET
# endpoint 200 times. Fails if any p95 exceeds 100 ms or the peak RSS exceeds 120 MB.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
port=${PORT:-18443}
url=http://127.0.0.1:$port
max_peak_rss_mb=120

cargo build --release --locked --manifest-path "$root/Cargo.toml" -p priscus-server
server=$root/target/release/priscus-server

work=$(mktemp -d)
server_pid=
trap '[ -z "$server_pid" ] || kill "$server_pid" 2>/dev/null; rm -rf "$work"' EXIT

cat >"$work/server.toml" <<TOML
listen = "127.0.0.1:$port"
public_url = "$url"
data_dir = "$work"
agents_dir = "$work"

[resolver]
interval = "24h"
TOML

"$server" --config "$work/server.toml" serve >"$work/server.log" 2>&1 &
server_pid=$!
until curl -fs "$url/healthz" >/dev/null; do
    kill -0 "$server_pid" || { cat "$work/server.log"; exit 1; }
    sleep 0.1
done

python3 "$root/scripts/bench/seed.py" --url "$url" --server-bin "$server" \
    --config "$work/server.toml" --db "$work/priscus.db"

sleep 5
rss_mb() { awk -v key="$1:" '$1 == key { printf "%.1f", $2 / 1024 }' "/proc/$server_pid/status"; }
echo "idle RSS: $(rss_mb VmRSS) MB (target 40)"

status=0
python3 "$root/scripts/bench/latency.py" --url "$url" || status=1

peak=$(rss_mb VmHWM)
echo "peak RSS: $peak MB (limit $max_peak_rss_mb)"
if awk -v peak="$peak" -v max="$max_peak_rss_mb" 'BEGIN { exit !(peak > max) }'; then
    echo "peak RSS is over the limit" >&2
    status=1
fi
exit "$status"
