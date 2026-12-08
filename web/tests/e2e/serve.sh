#!/usr/bin/env bash
# Builds the dashboard and the server, then serves an empty temporary instance with one user
# and one host. seed.ts posts the example report once Playwright sees the server up.
set -euo pipefail

web=$(cd "$(dirname "$0")/../.." && pwd)
root=$web/..
dir=$web/test-results/server

rm -rf "$dir"
mkdir -p "$dir/data" "$dir/agents"
cat >"$dir/server.toml" <<TOML
listen = "127.0.0.1:18080"
public_url = "http://127.0.0.1:18080"
data_dir = "$dir/data"
agents_dir = "$dir/agents"
TOML

(cd "$web" && pnpm build)
(cd "$root" && cargo build -p priscus-server)
server="$root/target/debug/priscus-server"

printf 'correct horse battery' | "$server" --config "$dir/server.toml" user add admin@example.com --name "Ada Admin" --admin
"$server" --config "$dir/server.toml" host add web-01 --owner admin@example.com >"$dir/host-token"

exec "$server" --config "$dir/server.toml" serve
