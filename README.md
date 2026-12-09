# Priscus

[![CI](https://github.com/ssadras/Priscus/actions/workflows/ci.yml/badge.svg)](https://github.com/ssadras/Priscus/actions/workflows/ci.yml)

Priscus is a self-hosted service that shows, for every host and running app, which version of each package is actually deployed and which version is the latest upstream, and warns when something falls behind. It answers one question: what is out of date, where, and by how much?

## Status

Pre-1.0. The Must requirements of the first release are implemented, and v1.0.0 is not tagged yet: the checks on real machines (Gate 2 in the [Implementation Plan](docs/implementation.md) §8) are pending. Expect rough edges, and bug reports are welcome.

## Features

- **System packages:** apt (Debian, Ubuntu) and apk (Alpine), compared with the candidate in the host's own repositories, so a Debian 13 host is not "behind" because Debian 14 exists.
- **App dependencies:** Python (PyPI) and Node (npm), read from the virtualenv or `node_modules` the app actually runs in, never from manifests or lockfiles.
- **Containers:** packages and app dependencies inside running Docker and Podman containers, each container as its own source.
- **Drift classes:** `current`, `patch`, `minor`, `major` and `unknown`, with filters by environment, access, ecosystem, drift and name.
- **Ownership and visibility:** each host belongs to one or more users or is public. Users see only their own, shared and public hosts, in the dashboard, the API and alerts.
- **Rules:** ignore, pin and snooze known, deliberate gaps.
- **Alerts:** per-user email rules that announce new drift once, immediately, daily or weekly.
- **Environments and changes:** group hosts (`home`, `cloud`, `laptop`). Every version change is recorded, and the overview shows the recent ones; full history views are planned for Phase 3.
- **Lightweight:** one server binary with SQLite and the dashboard embedded, sized for a 1 vCPU / 1 GB VM. The agent is read-only and needs no inbound port.

## What it does not do

Priscus compares versions only. It does not look up vulnerabilities, CVEs or advisories, and it never installs, upgrades or patches anything. See the non-goals in the [Project Specification](Project%20Specification.md).

## How it works

An agent on each host collects what is installed and sends one full report to the server, outbound over HTTPS with a per-host token. The server resolves the latest version of each package from its upstream (PyPI, npm, or the host's own apt and apk repositories), computes drift, and serves the dashboard and API. The server never connects into a host. Details are in [Architecture](docs/architecture.md).

## Quick start

No release is published yet. Once v1.0.0 is out, install from the release tarball: [Operations](docs/operations.md) §1 covers installing the server and enrolling hosts, and the rest of that guide covers configuration, upgrades, backup and troubleshooting. Until then, build from source and run it locally as described in [CONTRIBUTING.md](CONTRIBUTING.md).

## Documentation

- [Project Specification](Project%20Specification.md): what and why
- [Architecture](docs/architecture.md): stack, components, data model, wire formats, security
- [Implementation Plan](docs/implementation.md): layout, conventions, testing, phases and gates
- [Coding Guidelines](docs/coding-guidelines.md): how code is written, binding for every contributor
- [Operations](docs/operations.md): install, configure, upgrade, back up and troubleshoot a server
- [Contributing](CONTRIBUTING.md): setup, checks and how to submit a change
- [Security policy](SECURITY.md): how to report a vulnerability
- [Code of Conduct](CODE_OF_CONDUCT.md)
- [Support](SUPPORT.md): where to ask questions
- [Changelog](CHANGELOG.md)

## Contributing

Bug reports, fixes, new ecosystems and docs are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first. Priscus is deliberately small, so open an issue to agree on a feature before writing code.

## Licence

[GNU Affero General Public License v3.0](LICENSE) (AGPL-3.0-only). You may use, study, change and share Priscus. If you distribute it, or let others use a modified version over a network, you must make the complete source of your version available under the same licence and keep the copyright notices. The dashboard's "Source code" link serves that purpose: if you run a modified server, point it at your source.
