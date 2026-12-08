#!/usr/bin/env bash
# `npm outdated` of an app vs its direct packages in Priscus. Usage: compare-npm.sh <app-dir>
set -euo pipefail

app=${1:?usage: compare-npm.sh <app-dir>}
# npm outdated exits 1 when anything is outdated.
(cd "$app" && npm outdated --json || true) | python3 "$(dirname "$0")/compare.py" npm "$app"
