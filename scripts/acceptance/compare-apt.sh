#!/usr/bin/env bash
# `apt list --upgradable` vs the host's system source in Priscus. Needs PRISCUS_URL,
# PRISCUS_HOST_ID and PRISCUS_TOKEN or PRISCUS_COOKIE (see compare.py).
set -euo pipefail

apt list --upgradable 2>/dev/null | python3 "$(dirname "$0")/compare.py" apt
