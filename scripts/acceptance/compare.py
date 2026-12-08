#!/usr/bin/env python3
"""Compare what a package manager reports as outdated with what Priscus shows for the same source.

Usage: compare.py apt | pip VENV | npm APP_DIR, with the local command's output on stdin.
Environment: PRISCUS_URL, PRISCUS_HOST_ID, and PRISCUS_TOKEN (personal API token) or
PRISCUS_COOKIE (a session cookie as "name=value", for servers without a token endpoint).
"""

import json
import os
import re
import sys
import urllib.request


def local_apt(text):
    """`apt list --upgradable` lines look like `curl/stable-security 8.14-2 amd64 [upgradable from: 8.14-1]`."""
    outdated = set()
    for line in text.splitlines():
        if "[upgradable from:" in line:
            name, _, rest = line.partition("/")
            outdated.add((name, rest.split()[1]))
    return outdated


def local_pip(text):
    return {(normalize_pypi(row["name"]), row["latest_version"]) for row in json.loads(text)}


def local_npm(text):
    # `npm outdated` prints nothing when everything is current. A package that is not installed has no "current".
    return {(name, row["latest"]) for name, row in json.loads(text or "{}").items() if "current" in row}


def normalize_pypi(name):
    return re.sub(r"[-_.]+", "-", name).lower()


def server_sources(host_packages, ecosystem, matches):
    return [source for source in host_packages["sources"]
            if source["ecosystem"] == ecosystem and matches(source)]


def server_outdated(sources):
    """npm rows count only when direct; other ecosystems report no `direct` and count as direct."""
    return {(package["name"], package["latest"])
            for source in sources
            for package in source["packages"]
            if package["drift"] != "current" and package["direct"] is not False}


def fetch_host_packages():
    headers = {}
    if token := os.environ.get("PRISCUS_TOKEN"):
        headers["Authorization"] = f"Bearer {token}"
    elif cookie := os.environ.get("PRISCUS_COOKIE"):
        headers["Cookie"] = cookie
    else:
        sys.exit("set PRISCUS_TOKEN or PRISCUS_COOKIE")
    url = f"{os.environ['PRISCUS_URL']}/api/v1/hosts/{os.environ['PRISCUS_HOST_ID']}/packages"
    with urllib.request.urlopen(urllib.request.Request(url, headers=headers)) as response:
        return json.load(response)


def main():
    kind = sys.argv[1]
    location = os.path.realpath(sys.argv[2]) if len(sys.argv) > 2 else None
    ecosystem, parse, matches = {
        "apt": ("deb", local_apt, lambda source: source["kind"] == "system"),
        "pip": ("pypi", local_pip, lambda source: source["location"].startswith(location + "/")),
        "npm": ("npm", local_npm, lambda source: location in (source["app"], source["location"])),
    }[kind]

    sources = server_sources(fetch_host_packages(), ecosystem, matches)
    if not sources:
        sys.exit(f"the server has no {ecosystem} source for {location or 'the system'} on this host")
    # System packages are judged by their candidate, not by a registry answer.
    unresolved = sum(1 for source in sources for package in source["packages"] if package["upstream"] is None)
    if unresolved and ecosystem != "deb":
        print(f"note: {unresolved} packages have no registry answer yet; wait for the resolver and rerun", file=sys.stderr)

    local, server = parse(sys.stdin.read()), server_outdated(sources)
    for label, only in (("only locally", local - server), ("only on the server", server - local)):
        for name, latest in sorted(only, key=str):
            print(f"{label}: {name} -> {latest}")
    print(f"{kind}: {len(local)} outdated locally, {len(server)} on the server, {len(local ^ server)} differ")
    sys.exit(1 if local != server else 0)


if __name__ == "__main__":
    main()
