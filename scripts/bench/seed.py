#!/usr/bin/env python3
"""Fill a running Priscus server with a benchmark fleet: one user, N hosts, one report per host.

Registry answers for every seeded pypi and npm package are written straight into the
database with next_check_at far in the future, so the resolver finds nothing due and the
bench never touches the internet.
"""

import argparse
import gzip
import json
import random
import sqlite3
import subprocess
import time
import urllib.request
from datetime import datetime, timezone

EMAIL = "bench@example.com"
PASSWORD = "bench-password-123"

DEB_SHARE, PYPI_SHARE = 0.60, 0.25  # the rest is npm
UPGRADABLE_SHARE = 0.10
DIRECT_NPM_PACKAGES = 15
NEVER_DUE = 10 * 365 * 86400

WORDS = """acl apt attr audit bash bzip2 cairo cups curl dbus dpkg expat ffi fontconfig freetype gcc
gcrypt glib gmp gnutls gpg harfbuzz icu idn2 jansson json krb5 ldap lz4 lzma mount ncurses nettle
nspr openssl p11 pam pango pcre2 png popt readline sasl seccomp selinux sqlite3 ssh systemd tasn1
tiff udev unistring uuid xml2 xz yaml zstd zlib http mime pool queue retry schema serve sort
stream template tracker""".split()


def deb_pool(rng):
    names = [f"{prefix}{word}{suffix}"
             for word in WORDS
             for prefix in ("lib", "")
             for suffix in ("", "-dev", "-common", "-doc", "-data", "-bin", "-tools")]
    rng.shuffle(names)
    return names


def pypi_pool(rng):
    names = [f"{prefix}{word}" for word in WORDS for prefix in ("", "python-", "django-", "flask-", "pytest-")]
    rng.shuffle(names)
    return names


def npm_pool(rng):
    names = [f"{prefix}{word}" for word in WORDS for prefix in ("", "@types/", "@babel/", "eslint-plugin-", "express-")]
    rng.shuffle(names)
    return names


def releases_of(rng, now):
    """Ascending [version, released_at, flags, requires_python] rows, as the resolver stores them."""
    majors = rng.randint(1, 3)
    versions = [f"{major}.{minor}.{patch}"
                for major in range(1, majors + 1)
                for minor in range(rng.randint(2, 6))
                for patch in range(rng.randint(1, 3))]
    return [[version, now - (len(versions) - i) * 20 * 86400, "", None] for i, version in enumerate(versions)]


def seed_registry_answers(db_path, releases_by_name, now):
    """releases_by_name: {(ecosystem, name): releases}."""
    with sqlite3.connect(db_path, timeout=30) as conn:
        for (ecosystem, name), releases in releases_by_name.items():
            conn.execute("INSERT OR IGNORE INTO packages (ecosystem, name) VALUES (?, ?)", (ecosystem, name))
            package_id = conn.execute(
                "SELECT id FROM packages WHERE ecosystem = ? AND name = ?", (ecosystem, name)
            ).fetchone()[0]
            latest_tag = releases[-1][0] if ecosystem == "npm" else None
            conn.execute(
                "INSERT OR REPLACE INTO upstream"
                " (package_id, status, releases, latest_tag, ok_at, checked_at, next_check_at)"
                " VALUES (?, 'ok', ?, ?, ?, ?, ?)",
                (package_id, json.dumps(releases), latest_tag, now, now, now + NEVER_DUE),
            )


def installed_version(rng, releases):
    """Mostly current or one step behind, sometimes far behind."""
    behind = rng.choices([0, 1, 2, 5], weights=[50, 25, 15, 10])[0]
    return releases[max(0, len(releases) - 1 - behind)][0]


def deb_packages(rng, pool, count):
    packages = []
    for name in rng.sample(pool, count):
        version = f"{rng.randint(1, 9)}.{rng.randint(0, 40)}.{rng.randint(0, 9)}-1"
        package = {"name": name, "version": version, "arch": "amd64"}
        if rng.random() < UPGRADABLE_SHARE:
            package |= {"candidate": f"{version}+deb13u1", "repo": "trixie-security"}
        packages.append(package)
    return packages


def registry_packages(rng, pool, count, releases_by_name, ecosystem):
    names = rng.sample(pool, count)
    packages = [{"name": name, "version": installed_version(rng, releases_by_name[(ecosystem, name)])} for name in names]
    if ecosystem == "npm":
        for index, package in enumerate(packages):
            package["direct"] = index < DIRECT_NPM_PACKAGES
    return packages


def build_report(index, deb, pypi, npm, now):
    return {
        "format": 1,
        "agent_version": "0.1.0",
        "generated_at": datetime.fromtimestamp(now, timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "host": {
            "hostname": f"bench-{index:02d}",
            "environment": "bench",
            "arch": "amd64",
            "os": {"id": "debian", "version_id": "13", "codename": "trixie", "name": "Debian GNU/Linux 13 (trixie)"},
        },
        "sources": [
            {"kind": "system", "ecosystem": "deb", "location": "/", "read_from": "/var/lib/dpkg/status",
             "channel": {"repos": [{"uri": "http://deb.debian.org/debian", "suite": "trixie", "components": ["main"]}]},
             "packages": deb},
            {"kind": "app", "ecosystem": "pypi", "location": "/srv/app/.venv/lib/python3.13/site-packages",
             "app": "/srv/app", "read_from": "/srv/app/.venv", "channel": {"python": "3.13"}, "packages": pypi},
            {"kind": "app", "ecosystem": "npm", "location": "/srv/web", "app": "/srv/web",
             "read_from": "/srv/web/node_modules", "packages": npm},
        ],
        "errors": [],
    }


def post_report(url, token, report):
    request = urllib.request.Request(
        f"{url}/api/v1/reports",
        data=gzip.compress(json.dumps(report).encode()),
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json", "Content-Encoding": "gzip"},
    )
    with urllib.request.urlopen(request):
        pass


def server_command(args, *command):
    return subprocess.run(
        [args.server_bin, "--config", args.config, *command],
        input=f"{PASSWORD}\n", capture_output=True, text=True, check=True,
    ).stdout.strip()


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--url", required=True)
    parser.add_argument("--server-bin", required=True)
    parser.add_argument("--config", required=True)
    parser.add_argument("--db", required=True, help="the server's priscus.db")
    parser.add_argument("--hosts", type=int, default=50)
    parser.add_argument("--packages", type=int, default=400, help="packages per host")
    args = parser.parse_args()

    rng = random.Random(1)
    now = int(time.time())
    deb_count = int(args.packages * DEB_SHARE)
    pypi_count = int(args.packages * PYPI_SHARE)
    npm_count = args.packages - deb_count - pypi_count
    deb, pypi, npm = deb_pool(rng), pypi_pool(rng), npm_pool(rng)
    releases_by_name = {("pypi", name): releases_of(rng, now) for name in pypi}
    releases_by_name |= {("npm", name): releases_of(rng, now) for name in npm}

    server_command(args, "user", "add", EMAIL, "--name", "Bench")
    tokens = [server_command(args, "host", "add", f"bench-{i:02d}", "--owner", EMAIL) for i in range(args.hosts)]
    seed_registry_answers(args.db, releases_by_name, now)

    started = time.perf_counter()
    for index, token in enumerate(tokens):
        report = build_report(
            index,
            deb_packages(rng, deb, deb_count),
            registry_packages(rng, pypi, pypi_count, releases_by_name, "pypi"),
            registry_packages(rng, npm, npm_count, releases_by_name, "npm"),
            now,
        )
        post_report(args.url, token, report)
    elapsed = time.perf_counter() - started
    print(f"seeded {args.hosts} hosts x {args.packages} packages, "
          f"{elapsed / args.hosts * 1000:.0f} ms per report")


if __name__ == "__main__":
    main()
