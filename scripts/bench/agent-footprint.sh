#!/usr/bin/env bash
# Agent footprint (architecture 5.9, implementation plan 6.6): one `run --print` against fixture
# apps. Fails above 50 MB max RSS (any process of the run, apt included) or 30 s wall time,
# or when a musl binary is over budget (agent 5 MB, server 20 MB; skipped when not built).
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
max_rss_mb=50
max_wall_secs=30
max_agent_bytes=$((5 << 20))
max_server_bytes=$((20 << 20))

cargo build --release --locked --manifest-path "$root/Cargo.toml" -p priscus-agent

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/apps"
cp -a "$root/testdata/python/app" "$work/apps/blog"
cp -a "$root/testdata/node/npm" "$work/apps/shop"
cat >"$work/agent.toml" <<TOML
server = "http://127.0.0.1:1"
token = "prs_h_footprint"
environment = "bench"

[apps]
paths = ["$work/apps/blog", "$work/apps/shop"]
systemd = false

[containers]
enabled = false
TOML

status=0
python3 - "$root/target/release/priscus-agent" "$work/agent.toml" "$max_rss_mb" "$max_wall_secs" <<'PY' || status=1
import json
import resource
import subprocess
import sys
import time

agent, config, max_rss_mb, max_wall_secs = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])

started = time.perf_counter()
run = subprocess.run([agent, "--config", config, "run", "--print"], capture_output=True, text=True)
wall_secs = time.perf_counter() - started
if run.returncode != 0:
    sys.exit(f"agent failed: {run.stderr}")

# Linux reports kilobytes; this is the largest single process in the tree, as `time -v` does.
rss_mb = resource.getrusage(resource.RUSAGE_CHILDREN).ru_maxrss / 1024
sources = json.loads(run.stdout)["sources"]
packages = sum(len(source["packages"]) for source in sources)
print(f"agent run: {len(sources)} sources, {packages} packages, max RSS {rss_mb:.1f} MB "
      f"(limit {max_rss_mb}), wall {wall_secs:.2f} s (limit {max_wall_secs})")
sys.exit(0 if rss_mb <= max_rss_mb and wall_secs <= max_wall_secs else 1)
PY

check_size() {
    local binary=$1 max_bytes=$2
    if [ ! -f "$binary" ]; then
        echo "skipped ${binary#"$root"/}: not built"
        return
    fi
    local bytes
    bytes=$(stat -c %s "$binary")
    echo "${binary#"$root"/}: $bytes bytes (limit $max_bytes)"
    [ "$bytes" -le "$max_bytes" ] || status=1
}

for target in "$root"/target/*-musl/release; do
    check_size "$target/priscus-agent" "$max_agent_bytes"
    check_size "$target/priscus-server" "$max_server_bytes"
done
exit "$status"
