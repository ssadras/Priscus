#!/usr/bin/env bash
# `pip list --outdated` of a venv vs its source in Priscus. Usage: compare-pip.sh <venv>
set -euo pipefail

venv=${1:?usage: compare-pip.sh <venv>}
"$venv/bin/pip" list --outdated --format=json | python3 "$(dirname "$0")/compare.py" pip "$venv"
