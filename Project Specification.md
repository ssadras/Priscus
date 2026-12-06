# Priscus — Project Specification

Dec 5, 2026 · @Sadra

## Overview

Priscus (Latin for "of former times", said PRIS-kus) is a self-hosted service that shows, for every host and running app, which version of each package is actually deployed and which version is the latest upstream. It warns when something falls behind. It answers one question: **what is out of date, where, and by how much?**

Today that answer means logging into each VM and running `apt list --upgradable`, `pip list --outdated`, `npm outdated` and similar by hand. Across a growing number of VMs, servers and laptops, nobody does that regularly.

The tracker covers two layers in one view:

- **System packages** installed by the OS package manager (apt first).
- **Application dependencies** of each running app, read from the environment the app actually runs in (pip, npm, Go modules and others), including apps inside containers.

Only what is installed and running counts. Source repositories, manifests and lockfiles that do not reflect a deployed app are ignored.

It compares versions only. It does **not** look up vulnerabilities, CVEs or advisories; a separate system already does that.

## Scope

**In scope**

- Inventory of installed versions on every enrolled host: system packages, app dependencies, and packages inside containers running on the host.
- Lookup of the latest available version for each package from its upstream source.
- Drift classification (patch, minor, major behind) and a dashboard to browse it.
- Ownership: each host belongs to one or more users, or is public. Each user sees only the hosts they own, share or that are public.
- Alerts that each user picks and customizes for themselves, sent by email first.
- Ignore and pin rules so known, deliberate gaps stop showing up as noise.
- History of what changed on each host and when.
- Grouping hosts into environments (for example `home`, `cloud`, `laptop`) and filtering by them.

**Non-goals**

- Vulnerability, CVE or advisory checking.
- Installing, upgrading or patching anything. The tracker reads; it never changes a host.
- Opening pull requests or editing dependency files (Renovate's job).
- Tracking code repositories, manifests or lockfiles that do not match what a host is running.
- License compliance or SBOM management.
- General host monitoring (CPU, disk, uptime).
- Container image tag tracking (for example `postgres:16.4` while a newer `16.x` exists) in the first release. Packages inside running containers are covered.

## Users, ownership and visibility

Each person has their own account and sees only the hosts they have access to. Every host has an access setting:

| Access | Who sees it | Example |
| --- | --- | --- |
| Owned | Its owners: one user or several | A personal VM; a VM two people share |
| Public | Every user | A service everyone relies on |

A user sees the hosts they own, the hosts they co-own and every public host. Nothing else appears for them anywhere: dashboard, search, API or alerts. Owners manage a host's rules, owners and access; a public host still lists owners, and other users can only view it.

**Agents report outbound only.** Each host pushes its report to the server. The server never opens a connection into a host, and no host needs an inbound port.

## Core concepts

Everything hangs off one chain: an **environment** holds **hosts**, a host runs **sources**, and a source has **packages** with an installed and a latest version.

| Concept | Meaning | Example |
| --- | --- | --- |
| Environment | A named group of hosts | `home`, `cloud`, `laptop` |
| Host | One machine, VM or server that runs an agent | `web-01` |
| Owners | The one or more users a host belongs to | alice, bob |
| Access | Owned (visible to its owners) or Public (visible to everyone) | Public |
| Source | One thing on a host whose packages are listed: the OS, one app, or one running container | `apt`, `/srv/blog` (pip), container `wiki` |
| Ecosystem | Where a package's versions come from | Debian, PyPI, npm, Go, crates.io |
| Package | A named package within an ecosystem | `flask` on PyPI |
| Installed version | The version actually installed where the app runs | 3.0.2 |
| Latest version | The newest stable version upstream, within the source's channel | 3.1.0 |
| Drift | The gap between installed and latest | minor, 1 behind |
| Rule | An ignore, pin or snooze attached to a package, source, host or environment | ignore majors for `django` |
| Alert rule | A user's own choice of what to be told about, and how | email me about majors on my hosts, weekly |

**Channels matter for system packages.** For apt, "latest" means the newest version in the host's own configured repositories (for example Debian 13 security and updates), not the newest Debian release. A host on Debian 13 is not behind because Debian 14 exists.

**Only what is running counts.** The tracker reports the version actually installed where an app runs: its virtualenv or site-packages, its `node_modules`, the build information inside its Go binary, the filesystem of its container. Manifests and lockfiles are never used as a stand-in, and code that is not deployed is not reported.

## Functional requirements

Requirements are numbered so code, issues and tests can refer to them. **Must** items make the first usable release; **Should** items follow; **Could** items are nice to have.

### Agent (runs on each host)

| ID | Priority | Requirement |
| --- | --- | --- |
| A1 | Must | Collect installed system packages with name, version and source repository. Debian/apt first. |
| A2 | Must | Collect app dependencies from the environment each app actually runs in, never from manifests or lockfiles alone. |
| A3 | Must | Send one full report per run to the server over HTTPS, outbound only, authenticated by a per-host token. |
| A4 | Must | Run on a schedule (default every 6 hours) and on demand from the command line. |
| A5 | Must | Read-only: never install, upgrade or write outside its own config and state. Runs without root where the data allows. |
| A6 | Must | Configured by one small file: server URL, token, environment, app paths. Owners and access are set on the server. |
| A10 | Must | Read packages inside running containers on the host: OS packages and app dependencies in each container's filesystem, each container reported as its own source. |
| A7 | Should | Auto-discover running apps from running services and processes, and under listed roots (for example `/srv`, `/opt`). |
| A8 | Should | Report the OS release and configured package repositories so the server knows each host's channel. |
| A9 | Should | Retry with backoff when the server is unreachable; never queue more than the latest report. |
| A11 | Could | Collect extra system sources: Flatpak, Snap, Homebrew, Windows winget. |

### Ecosystems

| Ecosystem | What is read on the host | Upstream for latest | Priority |
| --- | --- | --- | --- |
| Debian / Ubuntu (apt) | dpkg database, apt policy | The host's own repos, via the candidate the host already knows | Must |
| Alpine (apk) | Installed package database, mainly inside containers | The container's own repos | Must |
| Python (PyPI) | Installed distributions in the app's virtualenv or site-packages | PyPI JSON API | Must |
| Node (npm) | The installed `node_modules` tree | npm registry | Must |
| Go | Build information embedded in the deployed binary | Go module proxy | Should |
| Rust (crates.io) | Dependency information embedded in the deployed binary, where the build includes it | crates.io API | Should |
| PHP (Composer) | `vendor/composer/installed.json` | Packagist | Could |
| Ruby (RubyGems) | Gems installed for the app's bundle | RubyGems API | Could |
| Fedora (dnf), Arch (pacman) | Local package database | The host's own repos | Could |

Adding an ecosystem must mean adding one collector and one upstream lookup, with no change elsewhere.

### Latest-version resolution (server)

| ID | Priority | Requirement |
| --- | --- | --- |
| L1 | Must | Resolve the latest stable version of each distinct package once per cycle, shared across all hosts that use it. |
| L2 | Must | Ignore pre-releases (alpha, beta, rc, dev) unless the installed version is itself a pre-release or a rule allows them. |
| L3 | Must | Cache upstream answers (default 12 hours) and respect registry rate limits. |
| L4 | Must | For system packages, use the host's reported candidate version as "latest" rather than querying a distro mirror. |
| L5 | Must | Compare versions with each ecosystem's own rules (PEP 440, semver, Debian version ordering), never as plain strings. |
| L6 | Should | Also record the newest version within the current major, so a gap can read "3.0.2 → 3.0.9 (patch), 4.1.0 available". |
| L7 | Should | Record each latest version's release date, to show how long a package has been behind. |
| L8 | Should | Mark packages as unknown when upstream lookup fails, and show the last known answer with its age. |
| L9 | Could | Flag packages that are deprecated, yanked or abandoned upstream (no release in a configurable period). |

### Drift

| ID | Priority | Requirement |
| --- | --- | --- |
| D1 | Must | Classify each package as up to date, patch behind, minor behind, major behind or unknown. |
| D2 | Must | Count releases behind where the ecosystem exposes a version list. |
| D3 | Must | Roll drift up to source, host and environment as counts per class. |
| D4 | Should | Show age of drift: days since the first newer release came out. |
| D5 | Should | Flag apt hosts that need a reboot (running kernel older than installed). |

### Rules

| ID | Priority | Requirement |
| --- | --- | --- |
| R1 | Must | Ignore a package entirely, at package, source, host or environment level. |
| R2 | Must | Pin a version range as accepted (for example "stay on 3.x"), so newer majors are shown but not counted as drift. |
| R3 | Must | Snooze a specific drift until a date or until a newer version appears. |
| R4 | Should | Every rule records who made it, when and an optional reason. |

Only a host's owners can set rules on it, and those rules apply for everyone who sees the host.

### Dashboard

| ID | Priority | Requirement |
| --- | --- | --- |
| U1 | Must | Overview: counts of drift by class across the hosts the user can see, and those hosts sorted by how far behind they are. |
| U2 | Must | Host view: every source on the host, every package with installed, latest and drift class. |
| U3 | Must | Package view: one package across every visible host, showing which versions are deployed where. |
| U4 | Must | Filter by environment, access (mine, co-owned, public), ecosystem, drift class; search by package name. |
| U5 | Must | Show stale hosts: no report within a configurable window (default 24 hours). |
| U6 | Should | Host and package history: when each version appeared and changed. |
| U7 | Should | Manage rules from the UI, next to the package they apply to. |
| U8 | Should | Enroll a host from the UI: set its owners and access, generate a token, show the one-line agent install command. |
| U9 | Could | Export current state as CSV or JSON. |

### Alerts

Every user builds their own alerts. Nothing is sent by default beyond a single starter rule the user can change or delete.

| ID | Priority | Requirement |
| --- | --- | --- |
| N1 | Must | Each user creates, edits and deletes their own alert rules. A rule chooses which hosts (all visible, mine only, chosen hosts or environments), which ecosystems or packages, the minimum drift class, and whether stale hosts count. |
| N2 | Must | Each rule chooses its timing: immediately, daily digest or weekly digest. |
| N3 | Must | Email is the delivery channel for the first release. |
| N4 | Must | An alert fires once per new drift or stale host that matches a rule, and never repeats for the same gap. |
| N5 | Must | A user only ever receives alerts about hosts they can see. |
| N6 | Should | Mute a rule for a period without deleting it. |
| N7 | Should | Preview which current drift a rule would match before saving it. |
| N8 | Should | Choose the email layout per rule: grouped by host or by package. |
| N9 | Could | More channels later (push, webhook, chat) behind the same delivery interface. |

### Accounts and access

| ID | Priority | Requirement |
| --- | --- | --- |
| P1 | Must | Separate login for each user. Each user sees only the hosts they own, co-own or that are public, enforced on the server for every page, API call and alert. |
| P2 | Must | A host has one or more owners, or is public. Any owner can change its owners and access. |
| P3 | Must | Host tokens can only submit reports for their own host; they cannot read anything. |
| P4 | Must | Revoke a host's token from the UI. |
| P5 | Could | Single sign-on through an existing identity provider. |

## Interfaces

The system has three parts: agents push reports in, the server resolves upstream versions out, and people read the dashboard and receive alerts. The server is the only part that talks to the internet.

&#91;embedded content: architecture · agents, server, upstreams, users\]

Every arrow is an outbound connection from the side it starts on; nothing connects into a host.

### Agent report

Each run sends one complete snapshot, which replaces the previous one for that host. The server works out what changed by comparing snapshots, so the agent stays simple and keeps no history.

A report carries:

- Host identity (from the token), hostname, environment.
- OS name and release, kernel running and installed, configured package repositories.
- Agent version and the time the report was made.
- One entry per source: its kind (system, app or container), path or container name, ecosystem, and where the versions were read from.
- One entry per package: name, installed version, and for system packages the candidate version the host's repos offer.
- Any collector errors, so a broken source shows as broken rather than empty.

The report format is versioned so older agents keep working after a server upgrade.

### Server API

| Endpoint purpose | Caller | Auth |
| --- | --- | --- |
| Submit a report | Agent | Host token |
| Read hosts, sources, packages, drift, history | Dashboard, scripts | User session or personal API token |
| Create, change, delete rules | Dashboard, scripts | User session or personal API token |
| Enroll and revoke hosts | Dashboard | User session |
| Health check | Monitoring | None, internal network only |

Every read the dashboard does goes through the same API, so anything visible in the UI is scriptable.

### Dashboard views

1. **Overview** — totals by drift class across visible hosts, worst hosts first, stale hosts, recent changes.
2. **Host** — sources on the host (OS, apps, containers), each expandable to its packages; reboot-needed flag; owners and access; last report time.
3. **Package** — one package across visible hosts: versions deployed per host, latest upstream, release date.
4. **Changes** — a timeline of versions installed, removed and upgraded on visible hosts.
5. **Rules** — every ignore, pin and snooze on visible hosts, with who set it and why.
6. **My alerts** — the user's own alert rules, with a preview of what each would match.
7. **Settings** — account, host enrollment, owners and access.

### Notifications

An alert email names the host, the source, the package, installed and latest versions and the drift class, with a link to the package in the dashboard. A digest groups the same information by host or by package, as the rule chooses. Email is the only channel at first; delivery sits behind one small interface so another channel is one addition later.

## Non-functional requirements

| Area | Requirement |
| --- | --- |
| Security | All agent traffic over HTTPS. Host tokens stored hashed on the server and readable only by the agent's user on the host. The server does not need to be reachable from the public internet. |
| Visibility | Access is checked on the server for every query. No page, API response or email ever includes a host the user cannot see. |
| Least privilege | The agent needs no inbound port, no root where avoidable, no write access to the apps it reads, and only read access to containers. The server holds no credentials for any host. |
| Agent footprint | A run finishes in under 30 seconds on a typical host and uses under 50 MB of memory. No resident process between runs unless the platform needs one. |
| Agent install | One command on a fresh Debian or Ubuntu host, with no build tools or language runtimes added beyond what the agent itself needs. |
| Server footprint | Comfortable on 1 vCPU, 1 GB RAM and 10 GB disk. |
| Network politeness | One upstream lookup per distinct package per cache period, not per host. A per-registry rate limit is configurable. |
| Scale | Handles 50 hosts and 20,000 package entries without the dashboard slowing down. |
| Reliability | A failing registry, a broken source or an offline host degrades one item, never the whole run or page. |
| Data retention | Current state kept forever; change history kept 1 year by default, configurable. |
| Backup | All server state lives in one database and one config directory, so backing up the server restores everything. |
| Deployability | Server installs and upgrades with one documented procedure. Configuration lives in files plus the database, nothing hand-edited inside containers. |
| Upgrades | Server stays compatible with agents one major report-format version behind. |
| Observability | Server and agent write plain structured logs. The server exposes a health endpoint and its own last-cycle status in the UI. |
| Time | All times stored in UTC, shown in the viewer's time zone. |

## Code standards

Code must be **clean, concise and human-like**. It should read as if an experienced developer wrote it by hand for people who will maintain it, not as generated boilerplate. These rules apply to every part of the project and to every contributor, human or AI.

**No code without a reason to exist**

- If there is no need for a function, it is not written. Logic used once stays inline unless naming it makes the code clearer.
- No speculative abstractions: no interfaces, base classes, factories, plugin systems or config options until a second real use needs them. The ecosystem and alert-channel extension points are the deliberate exceptions, because the spec requires them.
- No wrappers that only forward a call, no getters and setters that do nothing, no helpers for one line.
- Delete dead code, unused parameters and commented-out blocks rather than keeping them "just in case".

**Concise, readable code**

- Small files and functions with one clear job. Prefer fewer lines over clever lines; never trade readability for brevity.
- Names say what a thing is or does, in plain words. No `Manager`, `Helper`, `Util` or `Handler` names without a specific meaning.
- Use the language's and standard library's normal idioms before adding a dependency. Every dependency must justify itself.
- Handle the errors that can really happen, at the point where something useful can be done about them. No blanket catch-and-ignore, no defensive checks for impossible states.

**Comments and docs**

- Comments explain why, not what. No comments that restate the code, no banner comments, no docstrings on self-explanatory functions.
- A short README per component covering what it does, how to run it and how to configure it. No generated API essays.

**Consistency**

- One formatter and one linter per language, run automatically; their output is never argued about.
- Tests cover version comparison, drift classification, each collector against real sample files, and rule matching. Tests stay as plain as the code they check.
- Commits are small and describe the change in one line, with detail below only when needed.

## Milestones

Delivery runs in four phases. Each phase ends at a gate that must pass before the next starts. No dates are set; phases are ordered by priority, not by calendar.

&#91;embedded content: delivery roadmap · 4 phases, 3 gates\]

Phase 2 is the first release worth using daily: it completes every Must requirement.

**Acceptance checks**

1. **Version comparison** is correct for every supported ecosystem against a fixed test set, including pre-releases, epochs and Debian revisions.
2. **Drift on a real host** matches what `apt list --upgradable` reports on the host, and what `pip list --outdated` and `npm outdated` report inside each app's own environment, with no missing or extra entries.
3. **Containers:** packages reported for a running container match what its own package manager and app environment list.
4. **Visibility:** a user never sees a host they do not own, co-own or that is not public, through any page, API call or email.
5. **Rules** hide exactly the packages they target, at every level, and a snoozed drift returns when its date passes or a newer version appears.
6. **Alerts:** each alert rule fires once per new matching drift or stale host, at its chosen timing, and never for drift already reported or ruled out.
7. **Failure isolation:** a broken source, an offline registry or an offline host shows as an error on that item while everything else still updates.
8. **Footprint:** an agent run on a typical host stays within the time and memory limits under Non-functional requirements.
9. **Restore:** restoring the server's backup brings back all hosts, rules, alert rules and history.

## Open questions

- [ ] Tech stack for server, agent and dashboard: deliberately not decided here.
- [ ] Agent packaging: a single binary, a script, or a system package? This drives the footprint and install requirements.
- [ ] Which container runtimes come first: Docker, Podman, or both?
- [ ] Should image tag tracking follow in a later release?
- [ ] Email sending: our own mail server or a relay service?
- [ ] What starter alert rule does a new user get, if any?
- [ ] Without auto-discovery, are running apps found from listed paths only, or also from service definitions?
