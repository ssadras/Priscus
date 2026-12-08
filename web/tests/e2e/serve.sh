#!/usr/bin/env bash
# Builds the dashboard and the server, then serves an empty temporary instance with two users
# and two hosts, the second one public and owned by the second user. seed.ts posts a report
# for each once Playwright sees the server up.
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
printf 'correct horse battery' | "$server" --config "$dir/server.toml" user add dev@example.com --name "Dev Owner"
"$server" --config "$dir/server.toml" host add db-01 --owner dev@example.com --public >"$dir/host-token-db-01"

exec "$server" --config "$dir/server.toml" serve
