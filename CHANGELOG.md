# Changelog

All notable changes are listed here, grouped by requirement area ([Project Specification](Project%20Specification.md)). The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/). The report `format` is versioned independently and is named in each release's notes.

## [Unreleased]

First release, v1.0.0, pending the Gate 2 checks on real machines ([Implementation Plan](docs/implementation.md) §8). Report format 1.

### Agent

- Collects installed apt packages from the dpkg database and computes upgrade candidates in-process from the host's apt lists, without running `apt`.
- Collects apk packages from the installed-package database.
- Reads Python (virtualenv and site-packages) and Node (`node_modules`, including scoped and pnpm layouts) dependencies from the environment the app runs in, never from manifests or lockfiles.
- Finds apps to scan under configured paths and from running systemd services.
- Reads packages inside running Docker and Podman containers, each container as its own source, without executing anything in it.
- Reports the OS release and configured apt repositories.
- Sends one gzip-compressed report per run, outbound only with a per-host token, retries with backoff, and runs from a systemd timer or on demand (`run`, `run --print`, `check`).
- Read-only, with systemd hardening and optional capabilities (`--minimal` install drops them).

### Resolution and drift

- Resolves the latest stable version once per package per cycle, shared across hosts, for PyPI and npm with caching and backoff.
- Resolves apt and apk candidates from the repository indexes the host or container names, with an SSRF policy that refuses non-public addresses (`resolver.allow_private_repos` to opt out).
- Version ordering for Debian, apk, PEP 440 and SemVer; drift classes `current`, `patch`, `minor`, `major` and `unknown`.

### Visibility and accounts

- Users with invites, password reset, sessions and personal API tokens; hosts are owned by one or more users or public, and every query is scoped to the viewing user.
- Host enrollment from the dashboard or `priscus-server host add`, with token rotation and revocation.
- Environments for grouping and filtering hosts.

### Rules and alerts

- Ignore, pin and snooze rules on packages, sources, hosts and environments.
- Per-user email alert rules with immediate, daily and weekly timing, baselines so only new drift is announced, and a visibility re-check at send time.

### Dashboard

- Overview, hosts, host detail, packages and package views with filters for environment, access, ecosystem, drift and name; recent changes on the overview; account and admin pages; light and dark themes. Embedded in the server binary.

### Operations

- Single-binary server with SQLite, a frozen initial schema and numbered migrations with a pre-migration backup.
- `serve`, `migrate`, `backup`, `check-config`, `check-db`, `user` and `host` commands; daily housekeeping; `/healthz`.
- Install scripts and systemd units for server and agent, release tarballs for x86_64 and aarch64, and `restore-check.sh`.
- Login throttling, request limits, Content-Security-Policy and other security headers, and `trusted_proxies` for reverse proxies.
- CI for formatting, lints, tests, `cargo deny`, shellcheck and the dashboard, plus agent footprint and server benchmark jobs.

### Documentation

- Project specification, architecture, implementation plan, coding guidelines and operations guide; contributing guide, security policy, code of conduct and issue and pull request templates.

### Licence

- Released under the GNU Affero General Public License v3.0 (AGPL-3.0-only); the dashboard links to its source code.
