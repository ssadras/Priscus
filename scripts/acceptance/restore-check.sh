#!/usr/bin/env bash
# Restores a backup into a temporary directory and checks that a server can run on it
# (acceptance check 9). The live server and its files are not touched.
#
#   restore-check.sh /var/backups/priscus/priscus-20261208.db
#
# Needs priscus-server on PATH, or PRISCUS_SERVER set to its path, and curl.
set -euo pipefail

backup=${1:?usage: restore-check.sh BACKUP_FILE}
server=${PRISCUS_SERVER:-priscus-server}

[ -f "$backup" ] || { echo "restore-check: $backup is not a file" >&2; exit 1; }
command -v "$server" >/dev/null || { echo "restore-check: $server not found; set PRISCUS_SERVER" >&2; exit 1; }

work=$(mktemp -d)
server_pid=""
cleanup() {
    [ -z "$server_pid" ] || kill "$server_pid" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

mkdir "$work/data" "$work/agents"
install -m 0600 "$backup" "$work/data/priscus.db"
port=$((20000 + RANDOM % 30000))
cat >"$work/server.toml" <<TOML
listen = "127.0.0.1:$port"
public_url = "http://127.0.0.1:$port"
data_dir = "$work/data"
agents_dir = "$work/agents"
TOML
run() { "$server" --config "$work/server.toml" "$@"; }

echo "== the backup as it is"
run check-db | tee "$work/before.txt"
grep -qx 'integrity_check: ok' "$work/before.txt" || { echo "restore-check: integrity check failed" >&2; exit 1; }

echo "== migrating to this server's schema"
run migrate
run check-db >"$work/after.txt"
grep -qx 'integrity_check: ok' "$work/after.txt" || { echo "restore-check: integrity check failed after migrating" >&2; exit 1; }

echo "== row counts before and after migrating"
# Lines 3 on are "<table>: <rows>". A migration may add tables but must not lose rows.
changed=$(tail -n +3 "$work/before.txt" | grep -vxFf <(tail -n +3 "$work/after.txt") || true)
if [ -n "$changed" ]; then
    echo "restore-check: these tables changed while migrating:" >&2
    echo "$changed" >&2
    exit 1
fi
echo "unchanged"

echo "== starting a server on the restored database"
# The resolver starts working at once. A dead proxy keeps this check off the internet.
export HTTP_PROXY=http://127.0.0.1:9 HTTPS_PROXY=http://127.0.0.1:9 NO_PROXY=127.0.0.1
run serve >"$work/server.log" 2>&1 &
server_pid=$!
for _ in $(seq 1 30); do
    if [ "$(curl -fsS "http://127.0.0.1:$port/healthz" 2>/dev/null || true)" = ok ]; then
        echo "healthz: ok"
        echo "restore-check: passed"
        exit 0
    fi
    kill -0 "$server_pid" 2>/dev/null || break
    sleep 1
done
echo "restore-check: the server did not become healthy; its log:" >&2
cat "$work/server.log" >&2
exit 1
