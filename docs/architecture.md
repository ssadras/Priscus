# Priscus — Architecture

Status: approved design for implementation · Dec 2026
Companion documents: [Project Specification](../Project%20Specification.md) (what and why), [Implementation Plan](implementation.md) (how and in what order).

This document is the single technical reference for Priscus. It fixes the stack, the component boundaries, the data model, the wire formats and the rules every part follows. Requirement IDs (A1, L5, N4, …) refer to the specification. When code and this document disagree, one of them is wrong: fix the code or change the document in the same pull request.

---

## 1. Guiding principles

These decide the questions this document does not answer explicitly.

1. **Small server, honest client.** The server does three things only: accept reports, resolve upstream versions and enforce visibility. Everything else that can happen in the browser, such as sorting, filtering a loaded set, grouping and charting, does. The target is **under 64 MB resident at steady state on 1 vCPU / 1 GB**, with headroom for everything else on the VM.
2. **One process, one file.** The server is one static binary that serves the API and the embedded dashboard, and runs its own background jobs. All state lives in one SQLite file plus `/etc/priscus/`. There is no Redis, no queue, no separate worker and no Node runtime in production.
3. **Read-only, outbound-only.** The agent never writes outside its own config and never opens a port. The server never connects to a host. The server is the only component that talks to the internet.
4. **Snapshots, not deltas.** Each agent run sends a complete picture. The server derives history by diffing snapshots. Agents stay stateless and dumb; the logic lives in one place.
5. **Visibility by construction.** Every query that touches host data takes a `Viewer`. Code that has no `Viewer` cannot read host data. Hidden hosts return 404, never 403.
6. **Degrade one item, never the whole.** A broken collector, a failing registry or an offline host marks that item as errored and leaves the rest updating.
7. **Boring and few dependencies.** Prefer the standard library and well-known crates. Every dependency is listed in the implementation plan with its reason.

---

## 2. Decisions

The open questions in the specification are settled as follows.

| Question | Decision | Why |
| --- | --- | --- |
| Server and agent stack | **Rust** (edition 2024, stable toolchain) for both, in one Cargo workspace. | Small static binaries, predictable low memory, no runtime to install. |
| Database | **SQLite** (WAL mode) through `rusqlite` with the bundled SQLite. | One file to back up, zero administration, ample for 50 hosts and 20,000 entries (and far beyond). |
| Dashboard | **SvelteKit** (static adapter, SPA mode) + TypeScript. Built at release time and embedded into the server binary. | Rich client, small bundles, no Node at runtime. The UI reads only the public JSON API. |
| Agent packaging | **One static musl binary** per architecture (x86_64, aarch64), run by a systemd timer. Also shipped as a `.deb`. | No runtime or build tools on hosts; one-command install. |
| Container runtimes | **Docker and Podman** from the first container release, through the Docker-compatible API socket both expose. | One client covers both. Container filesystems are read via `/proc/<pid>/root`. |
| Container privilege | **Root optional.** Container scanning needs `CAP_SYS_PTRACE` + `CAP_DAC_READ_SEARCH` and socket access. Without them the agent reports host packages and apps, and records a collector error for containers. | Least privilege by default; operators opt in. |
| Image tag tracking | Deferred past the four phases. The report format leaves room for it (`container.image`). | Out of first-release scope. |
| Email | **Generic SMTP** (STARTTLS / implicit TLS / plain on localhost). | Works with a local MTA or any relay; no provider lock-in. |
| Starter alert rule | Every new user gets **"Weekly summary": major drift + stale hosts, hosts I own, weekly digest, grouped by host.** Editable and deletable. | Low noise, useful on day one. |
| App discovery before A7 | **Paths listed in the agent config + running systemd services.** Process and root scanning arrives with A7. | Catches most deployed apps without guessing. |
| TLS | The server can terminate TLS itself (rustls, cert and key files) or sit behind a reverse proxy. Agents can trust a private CA via `ca_file`. | A reverse proxy is optional, not required, on a small VM. |

---

## 3. System context

```mermaid
flowchart LR
  subgraph Hosts["Enrolled hosts (no inbound ports)"]
    A1["priscus-agent<br/>systemd timer"]
    C1[("containers<br/>via /proc/pid/root")]
    A1 --- C1
  end
  subgraph Server["priscus-server (1 process)"]
    API["HTTP API + embedded SPA"]
    JOBS["background jobs<br/>resolver · alerts · mailer · housekeeping"]
    DB[("SQLite<br/>priscus.db")]
    API --- DB
    JOBS --- DB
  end
  REG["Upstream registries<br/>PyPI · npm · Go proxy · crates.io<br/>Debian/Alpine repo indexes"]
  SMTP["SMTP relay / MTA"]
  U["Users' browsers"]

  A1 -- "HTTPS POST report<br/>(host token)" --> API
  JOBS -- "HTTPS GET" --> REG
  JOBS -- "SMTP" --> SMTP
  U -- "HTTPS (session)" --> API
```

Every arrow starts at the side that opens the connection. Nothing connects into a host.

### 3.1 Components

| Component | Form | Responsibility |
| --- | --- | --- |
| `priscus-agent` | Static binary, ~3 MB, runs for a few seconds every 6 h | Collect installed versions (and apt candidates) on the host and in running containers. Send one gzipped JSON report. Exit. |
| `priscus-server` | Static binary, ~15 MB including the SPA | Ingest reports, resolve upstream latest versions, compute drift, apply rules, store history, evaluate alerts, send email, serve the API and dashboard. |
| `web/` (SvelteKit) | Static files embedded in the server | All user-facing views. Talks only to `/api/v1`. |
| `priscus-report` crate | Rust library | The report wire types and format version, shared by agent and server so they cannot drift apart. |

---

## 4. Domain model

```
Environment 1─* Host 1─* Source 1─* Installed *─1 Package 1─1 Upstream
                 │
                 *─* User (owners)          Rule *─1 (scope: owned / environment / host / source)
                                            AlertRule *─1 User
```

### 4.1 Identities

These identities decide what "the same thing" means across reports. Get them wrong and history fills with noise.

| Entity | Identity | Notes |
| --- | --- | --- |
| Environment | `name` | Created when a report first names it. The agent config is the source of truth (A6). Empty environments are removed by housekeeping. |
| Host | Server-side `id`, bound to one host token | `name` is set at enrollment and editable. `hostname` comes from the latest report and is informational only. |
| Source | `(host, kind, ecosystem, container, location)` | `kind` ∈ `system`, `app`, `container`. `container` is the container **name** (IDs change on recreate), empty outside containers. `location` is `/` for the OS, the app directory for apps, the path inside the container for container apps. A container therefore yields one source per ecosystem it holds (for example `wiki`/`apk` at `/` and `wiki`/`pypi` at `/usr/local/lib/python3.12/site-packages`). The UI groups them under the container. |
| Package | `(ecosystem, normalized name)` | Normalization belongs to the ecosystem: PEP 503 for PyPI (lowercase, runs of `-_.` → `-`), case-encoded paths for Go, as-is for npm, Debian and Alpine. |
| Installed | `(source, package, version)` | One source can hold several versions of one package (nested `node_modules`). |
| Gap | `(source, package, installed version, drift class)` | The unit alerts deduplicate on (N4). A newer upstream minor does not create a new gap. Upgrading to a version that is still behind, or an escalation from minor to major, does. |
| Stale episode | `(host, last_report_at)` | One stale alert per period of silence. |

### 4.2 Ecosystem identifiers

| ID | Kind | Covers | Version rules | Latest comes from |
| --- | --- | --- | --- | --- |
| `deb` | system | Debian, Ubuntu (dpkg/apt) | Debian policy ordering (epoch, upstream, revision, `~`) | Host's apt candidate. If absent (typical in containers): the repo index of the source's own configured repos. |
| `apk` | system | Alpine | apk ordering (`_alpha` … `_rc` < release < `_p`, `-rN`) | Repo index of the source's `/etc/apk/repositories` (`APKINDEX.tar.gz`). |
| `pypi` | app | Python | PEP 440, including specifiers for `Requires-Python` | PyPI JSON API |
| `npm` | app | Node | SemVer 2.0 (loose inputs → `unknown`) | npm registry packument |
| `go` | app | Go modules from binaries | SemVer with `v` prefix; pseudo-versions are pre-releases | Go module proxy |
| `cargo` | app | Rust crates from `cargo auditable` binaries | SemVer | crates.io sparse index (versions, yanked) + API (dates, at most 1 request/s) |

Later: `composer`, `gem`, `rpm`, `pacman`, `flatpak`, `snap`, `brew`, `winget` (Phase 4).

### 4.3 Drift classes

`current` < `patch` < `minor` < `major`, plus `unknown`. Classification compares the installed version with the **effective latest** (see §8.5) by the position of the first differing release component:

| Ecosystem | Major | Minor | Patch |
| --- | --- | --- | --- |
| SemVer (`npm`, `go`, `cargo`) | X in X.y.z | y | z, or pre-release → its release |
| PEP 440 | epoch change or release[0] | release[1] | release[2+], post-release, or pre → release |
| Debian | epoch change or upstream component 0 | upstream component 1 | upstream component 2+, or **revision only** (`-2` → `-3`, `+deb13u1` → `+deb13u2`) |
| apk | component 0 | component 1 | component 2+, letter or `_p` suffix, or `-rN` only |

Components are the leading numeric dot-separated parts of the (upstream) version. If the structure can't be parsed but the versions differ and compare as older, the class is `minor`, which is conservative and visible. Unparseable versions are `unknown`. Positions are taken literally: `0.4 → 0.5` is minor, not major. That is predictable and documented, and a pin rule covers the projects that treat 0.x minors as breaking.

An installed version **newer** than the latest (local builds, yanked latest) is `current`.

---

## 5. Agent

### 5.1 Lifecycle

```
priscus-agent run           # collect + send (what the timer runs)
priscus-agent run --print   # collect + print the report JSON to stdout, send nothing
priscus-agent check         # validate config, show what would be scanned and which privileges are missing
priscus-agent version
```

One run:

1. Load `/etc/priscus-agent/agent.toml`.
2. Collect **system** sources (dpkg+apt or apk) on the host.
3. Discover and collect **apps** on the host: listed paths + running systemd services.
4. Discover and collect **containers**: for each running container, its OS packages and its apps.
5. Build one `Report`, serialize it as JSON, gzip it, POST it with retries (§5.8).
6. Exit 0 on success, 1 if the report could not be delivered, 2 on config error.

Collectors run **sequentially**, so peak memory is the largest collector rather than the sum of all of them. Every collector returns either packages or an error string; one failing never aborts the run.

There is no resident process. Scheduling is systemd's job (`priscus-agent.timer`: `OnBootSec=5min`, `OnUnitActiveSec=6h`, `RandomizedDelaySec=15min`, `Persistent=true`). Where there is no systemd, a cron line does the same.

### 5.2 Configuration

One TOML file, readable only by root and the agent user (`0640 root:priscus-agent`):

```toml
server = "https://priscus.internal"
token = "prs_h_3k9…"             # or token_file = "/etc/priscus-agent/token"
environment = "home"
# ca_file = "/etc/priscus-agent/ca.pem"   # trust a private CA

[apps]
paths = ["/srv/blog", "/opt/wiki"]   # always scanned
systemd = true                       # also scan running services (default true)
# roots = ["/srv", "/opt"]           # A7, Phase 3: scan these roots for apps

[containers]
enabled = true                       # default true; reported as an error if privileges are missing
# sockets = ["/run/docker.sock"]     # default: auto-detect (see §5.6)
```

Unknown keys are an error (a typo should fail loudly). Owners and access are not configured here: they live on the server (A6).

### 5.3 The `Root` abstraction

Every collector reads files through a `Root`: the host's `/`, or a container's `/proc/<pid>/root`. The same dpkg, apk, Python and Node code then serves hosts and containers.

`Root` opens paths with `openat2(…, RESOLVE_IN_ROOT | RESOLVE_NO_MAGICLINKS)` (Linux ≥ 5.6, through `rustix`). This matters for two reasons:

- **Correctness.** An absolute symlink inside a container (`/usr/lib/python3 → /usr/lib/python3.12`) must resolve inside the container, not on the host. Plain `open("/proc/<pid>/root/…")` resolves absolute links against the host root.
- **Safety.** A hostile container cannot point the agent at host files with symlinks.

On kernels without `openat2`, `Root` falls back to resolving symlinks component by component within the root. Code outside `root.rs` never builds container paths by string concatenation.

### 5.4 System collectors

**dpkg + apt (`deb`)**, on the host:

- Installed packages and versions come from parsing `/var/lib/dpkg/status` directly: entries with `Status: install ok installed`, keeping `Package`, `Version`, `Architecture`. This is fast and needs no subprocess.
- Candidates and repo are computed in the agent from `/var/lib/apt/lists/*_Packages`, with no subprocess. Each file is streamed paragraph by paragraph, and only versions of installed packages are kept. The `Release` or `InRelease` header next to a list gives its `Suite`, `NotAutomatic` and `ButAutomaticUpgrades`. Priorities follow apt_preferences(5): installed 100, normal repositories 500, `NotAutomatic` 1 (100 with `ButAutomaticUpgrades`), `APT::Default-Release` 990, and the pins in `/etc/apt/preferences` and `preferences.d` (`Package` names and globs, `Pin: release`, `version` and `origin`). The highest priority wins, then the highest version, and below priority 1000 an installed version is never downgraded. Unsupported pin forms (regular expressions, character classes) are logged and ignored. The result matches `apt-cache policy` and `apt list --upgradable` (acceptance check 2). The reason for not asking apt: its cache needs about 80 MB on a real host, which breaks the footprint budget (§5.9). Compressed lists (`Acquire::GzipIndexes`) are not read, because the agent links no decompressor. Without readable lists, packages have no candidate. The agent never runs `apt update`. It reports the mtime of `/var/lib/apt/lists` as `lists_updated_at`, so the UI can warn when apt metadata is old.
- OS release from `os-release`, configured repos from `sources.list` and `sources.list.d/*.{list,sources}` (one-line and deb822 formats) (A8). Kernel: `uname -r` plus installed `linux-image-*` versions. `reboot_required` is set when `/run/reboot-required` exists or the newest installed kernel differs from the running one (D5).

**dpkg (`deb`) in containers**: same status parsing (distroless images have no `status` file, only one stanza per package in `/var/lib/dpkg/status.d`, which is read instead; `os` is always sent so the server can fall back to the distribution's default repos when there are no sources) and the same candidate code through `Root`, so a container's `/var/lib/apt/lists` and `/etc/apt` are read like the host's. The agent never execs inside a container. If the container has no uncompressed lists, it sends no candidate, and the server resolves from the repo index (§8.4).

**apk (`apk`)**: parses `/lib/apk/db/installed` (`P:` name, `V:` version, `o:` origin) and reports `/etc/apk/repositories` plus `/etc/alpine-release`. There are no candidates on the agent; the server resolves them from the repo index.

### 5.5 App collectors and discovery

**Discovery** produces *app candidates*: `(root, directory, optional pid, optional executable)`.

- Each `apps.paths` entry → candidate with that directory.
- `systemd = true`: one `systemctl show --state=running --property=Id,MainPID,WorkingDirectory,ExecStart --no-pager '*.service'` call (the pattern is needed: `show` without a unit describes the manager). For each service, the candidate is its `WorkingDirectory` (or the cwd of `MainPID`) plus `/proc/<MainPID>/exe` (the `ExecStart` path when the process cannot be read). Services whose executable is owned by dpkg (one batched `dpkg-query -S` call) and that have no app directory (cwd `/`) are skipped: they are system daemons, already reported. A service run by a packaged interpreter from an app directory, such as `/usr/bin/node` in `/srv/shop`, stays a candidate.
- Containers: the container's main process (`State.Pid`) and its direct children → candidates inside the container `Root`, using the process cwd and exe.
- Phase 3 (A7): every running process with a non-system exe, plus first-level directories under `apps.roots`.

Each **app collector** inspects a candidate and either claims it or ignores it. Claimed locations are de-duplicated, so two gunicorn workers produce one source.

| Collector | Claims a candidate when | Reads | Notes |
| --- | --- | --- | --- |
| `python` | The exe lives in a venv (`pyvenv.cfg` found walking up), or the directory holds `.venv/`, `venv/` or `env/` with `pyvenv.cfg`, or the process is a system Python | `*.dist-info/METADATA` (`Name`, `Version`) and legacy `*.egg-info/PKG-INFO` in the venv's `site-packages` | Location = the venv's site-packages. Dists whose `INSTALLER` file names a system package manager (`debian`, `apk`, `rpm`, …) are skipped, so apt-owned modules are never double-counted. Reports the Python `major.minor` (from `pyvenv.cfg` `version` or the `pythonX.Y` path) as channel info. |
| `node` | The exe is `node`, or the directory contains `node_modules/` | Every `package.json` (`name`, `version`) at `node_modules/<pkg>`, `node_modules/@scope/<pkg>`, nested `node_modules`, and pnpm's `node_modules/.pnpm/*/node_modules/*` | Location = the app directory. `direct = true` for names listed in the app's own `package.json` `dependencies`/`optionalDependencies`/`devDependencies`. The manifest only labels; versions always come from `node_modules`. |
| `gobin` (Phase 3) | The exe has a `.go.buildinfo` section | Embedded module list (`dep` lines, with `=>` replacements resolved) | Location = executable path. The main module is not reported as a dependency. |
| `rustbin` (Phase 3) | The exe has a `.dep-v0` section (cargo-auditable) | zlib-compressed JSON dependency tree | `direct` from the root package's edges. Binaries without the section are reported as an informational source error ("built without cargo-auditable"). |

**Extension point.** System and app collectors implement one small trait each and are listed in one registry slice. Adding an ecosystem on the agent side means adding one module and one line in that list:

```rust
pub trait AppCollector {
    fn ecosystem(&self) -> &'static str;
    /// Where this ecosystem's packages live for this candidate, if it has any.
    fn locate(&self, root: &Root, app: &AppCandidate) -> Option<PathBuf>;
    fn collect(&self, root: &Root, location: &Path) -> Result<Collected, String>;
}
```

`Collected` holds the packages plus collector-specific channel info (Python version, for example).

### 5.6 Containers

- **Runtime API.** The agent tries these sockets in order, each one that exists: `/run/docker.sock`, `/var/run/docker.sock`, `/run/podman/podman.sock`, `/run/user/*/podman/podman.sock` (rootless Podman), or the configured `sockets`. It speaks HTTP/1.0 over the Unix socket with `Connection: close` (about 60 lines on `std::os::unix::net::UnixStream`, no HTTP library) and calls `GET /containers/json` and `GET /containers/{id}/json` for `Name`, `Config.Image`, `State.Pid`. The same container seen through two sockets is de-duplicated by ID.
- **Filesystem.** The agent reads `/proc/<pid>/root` through `Root`. It is read-only, never execs into the container and never copies its filesystem.
- **Privileges.** Reading `/proc/<pid>/root` of another user's process needs `CAP_SYS_PTRACE`. Reading files not owned by the agent user needs `CAP_DAC_READ_SEARCH`. Socket access needs membership in the `docker` group, or root for rootful Podman. The shipped systemd unit grants exactly those capabilities to the unprivileged `priscus-agent` user (§12.4). `check` lists what is missing. Missing privileges produce one collector-level error (`scope: "containers"`), not a failed run.
- **Distroless and scratch images**: these have no package database, so the OS source is omitted, but the main binary's Go or Rust build info is still collected (Phase 3).

### 5.7 Report building

The report is built in memory as `priscus_report::Report`, serialized with `serde_json`, and compressed with `flate2` on the fly. A host with 5,000 entries is about 600 KB of JSON and about 60 KB gzipped.

### 5.8 Sending and retries (A3, A9)

- `POST {server}/api/v1/reports` with `Authorization: Bearer <token>`, `Content-Type: application/json`, `Content-Encoding: gzip`, through `ureq` with rustls (blocking; the agent has no async runtime).
- Retry on connection errors, 5xx, 408 and 429: up to 4 attempts with exponential backoff (30 s, 2 min, 8 min, plus jitter), honoring `Retry-After`. Other 4xx responses fail at once, because retrying would not help.
- Nothing is queued on disk: the next run builds a fresh report (A9, "never queue more than the latest report").

### 5.9 Footprint budget

| Item | Budget | How |
| --- | --- | --- |
| Binary | ≤ 5 MB | musl static, `opt-level="s"`, `lto`, `strip`, `panic="abort"` |
| Peak RSS (agent process) | ≤ 30 MB | Sequential collectors, streaming parsers for dpkg status and package lists (apt candidates included), no async runtime |
| Peak RSS of the whole run | ≤ 50 MB | No subprocesses for packages: apt's own cache would need about 80 MB on a real host |
| Wall time, typical host | ≤ 10 s (limit 30 s) | One systemctl call, one dpkg-query call; apt lists are streamed once, and directory walks read only the metadata files |

These are checked in CI (implementation plan, acceptance check 8).

---

## 6. Report format (wire contract)

Defined once in `crates/report` and used by both binaries.

### 6.1 Versioning

- `format` is an integer **major** version, currently `1`.
- Adding an optional field does **not** bump it. The server never uses `deny_unknown_fields` on report types, so newer agents work with older servers for additive changes.
- Removing or changing the meaning of a field bumps `format`. Today only format 1 exists and the server accepts only it. When format 2 is introduced, the server also accepts `format ∈ {current, current − 1}` and converts the older shape to the current one in exactly one function (`report::upgrade`), added with that change. Anything else is rejected with 415 and a message naming the supported formats.

### 6.2 Shape

```jsonc
{
  "format": 1,
  "agent_version": "0.4.0",
  "generated_at": "2026-12-06T10:15:00Z",
  "host": {
    "hostname": "web-01",
    "environment": "cloud",
    "arch": "amd64",
    "os": { "id": "debian", "version_id": "13", "codename": "trixie", "name": "Debian GNU/Linux 13 (trixie)" },
    "kernel": { "running": "6.12.9-amd64", "installed": ["6.12.9-amd64", "6.12.12-amd64"] },
    "reboot_required": true
  },
  "sources": [
    {
      "kind": "system",                  // system | app | container
      "ecosystem": "deb",
      "location": "/",
      "read_from": "/var/lib/dpkg/status",
      "channel": {                       // ecosystem-specific, all optional
        "repos": [{ "uri": "http://deb.debian.org/debian", "suite": "trixie-updates", "components": ["main"] }],
        "lists_updated_at": "2026-12-06T06:02:11Z"
      },
      "packages": [
        { "name": "curl", "version": "8.11.1-1", "candidate": "8.11.1-1+deb13u1", "repo": "trixie-security", "arch": "amd64" }
      ]
    },
    {
      "kind": "app", "ecosystem": "pypi",
      "location": "/srv/blog/.venv/lib/python3.12/site-packages",
      "app": "/srv/blog",                 // the app directory, for display and grouping
      "read_from": "/srv/blog/.venv",
      "channel": { "python": "3.12" },
      "packages": [{ "name": "flask", "version": "3.0.2" }]
    },
    {
      "kind": "container", "ecosystem": "apk", "location": "/",
      "container": { "name": "wiki", "id": "4f1c…", "image": "ghcr.io/acme/wiki:2.3", "runtime": "podman" },
      "read_from": "/lib/apk/db/installed",
      "channel": { "os": { "id": "alpine", "version_id": "3.21.2" },
                   "repos": [{ "uri": "https://dl-cdn.alpinelinux.org/alpine/v3.21/main" }] },
      "packages": [{ "name": "musl", "version": "1.2.5-r8" }]
    },
    {
      "kind": "app", "ecosystem": "npm", "location": "/srv/shop", "app": "/srv/shop",
      "read_from": "/srv/shop/node_modules",
      "error": "permission denied: /srv/shop/node_modules",   // broken source: kept, shown as broken
      "packages": []
    }
  ],
  "errors": [
    { "scope": "containers", "message": "no access to /run/docker.sock (need group docker)" }
  ]
}
```

`npm` packages carry `"direct": true|false`; other ecosystems omit it (meaning "not applicable", counted as direct).

### 6.3 Server-side validation

Validation rejects the report with 400 and a precise message when any of these fail:

- Decompressed body ≤ 64 MB and compressed body ≤ 16 MB (guards against zip bombs); ≤ 1,000 sources; ≤ 200,000 packages.
- Strings are valid UTF-8 and ≤ 1,024 bytes (names and versions ≤ 256).
- `ecosystem` is known to the server. If it isn't, that source is stored with the error "ecosystem not supported by this server" instead of rejecting the whole report.
- Host identity comes **only** from the token. `hostname` is informational.
- `generated_at` must be newer than the last accepted report for the host, otherwise 409. A late retry can never overwrite a fresher snapshot.

---

## 7. Server: process model and modules

### 7.1 Runtime

- `tokio` multi-thread runtime with **2 worker threads** and **≤ 8 blocking threads** (configurable), which caps thread stacks and memory.
- `axum` for HTTP; `tower-http` only for response compression (gzip) on API JSON. Static assets are served precompressed (brotli and gzip variants embedded at build time), so no CPU is spent compressing them at runtime.
- Optional built-in TLS through `axum-server` + rustls.
- Database access goes through `tokio::task::spawn_blocking`. SQLite calls are short and synchronous.

### 7.2 Database access

- **One writer connection** behind a `Mutex`. All writes go through it, so there is never `SQLITE_BUSY` between our own writers. Write transactions are kept short (one report ingest ≈ 50–300 ms).
- **Four reader connections** in a small fixed pool, read-only (`query_only = ON`). WAL lets readers run alongside the writer.
- Pragmas: `journal_mode=WAL`, `synchronous=NORMAL`, `foreign_keys=ON`, `busy_timeout=5000`, `cache_size=-4000` (4 MB per connection, so at most 20 MB in total), `temp_store=MEMORY`.
- Migrations: numbered SQL files embedded in the binary and applied at startup inside one transaction, tracked with `PRAGMA user_version`. Before applying any migration the server writes `priscus.db.pre-v<N>` with `VACUUM INTO` (mode 0600, the newest three kept), so an upgrade can always be rolled back. From v1.0.0 `0001_init.sql` is frozen and a test enforces it.
- Timestamps are `INTEGER` Unix seconds in UTC everywhere.

### 7.3 Module map (`crates/server/src`)

| Module | Owns |
| --- | --- |
| `main.rs` | CLI (`serve`, `migrate`, `backup`, `check-db`, `user …`, `host …`, `check-config`), startup, job spawning |
| `config.rs` | `server.toml` parsing and defaults |
| `db/` | Connection setup, migrations, the writer/reader split |
| `auth/` | Passwords (argon2id), sessions, personal API tokens, host tokens, `Viewer` |
| `api/` | Routers and handlers, one file per resource; `error.rs` maps errors to JSON |
| `ingest.rs` | Report validation, snapshot diff, history rows |
| `ecosystem/` | The `Ecosystem` trait, the registry, and one module per ecosystem (version parsing and comparison, classification, upstream fetch) |
| `resolve.rs` | The upstream resolution cycle, per-registry rate limits, repo index fetching |
| `drift.rs` | Drift computation and the effective-state recompute |
| `rules.rs` | Rule validation and matching |
| `alerts.rs` | Alert rule matching, gap recording, digest scheduling, email rendering |
| `mail.rs` | The `Channel` trait, the SMTP channel, the outbox worker |
| `housekeeping.rs` | The daily cleanup job (§8.8) |
| `jobs.rs` | Periodic task loop and the cycle status shown in the UI |
| `assets.rs` | Embedded SPA, cache headers, SPA fallback |

---

## 8. Server: pipelines

### 8.1 Ingest (A3, history)

`POST /api/v1/reports` (host token):

1. Authenticate: `SHA-256(token)` → host. A revoked token (hash is NULL) gets 401.
2. Decompress with limits, parse, validate (§6.3).
3. **One write transaction:**
   1. Upsert the environment; update host metadata (`last_report_at`, OS, kernel, reboot flag, agent version, collector errors).
   2. For each reported source: upsert it by identity and set `last_seen_at`, `channel` and `error`.
      - **Source with `error`**: keep its existing installed rows untouched. It shows as broken with its last known packages, not as empty.
      - **Otherwise**: load the existing rows into a `HashMap<(package_id, version), row>`, upsert package identities, and diff. If a package's only version changed, record one `upgraded` or `downgraded` change; otherwise record `added` and `removed`. Update `candidate` and `repo` on unchanged rows.
   3. Sources present before but missing now are deleted (`source_removed` change), **unless** the report carries a collector-level error for that source's scope (`system`, `apps`, `containers`). A broken container runtime must not look like every container stopped.
   4. Run `drift::recompute(Host)` for this host in the same transaction. It takes milliseconds, and the snapshot and its drift then always change together.
4. After commit: package IDs with no upstream data go to the resolver through a `tokio::sync::Notify`, and alert evaluation runs for the host's gaps in a spawned task. The agent gets `200 {"host": "<name>"}` as soon as the snapshot is stored.

### 8.2 The `Ecosystem` trait (extension point)

```rust
pub trait Ecosystem: Send + Sync {
    fn id(&self) -> &'static str;                         // "pypi"
    fn normalize(&self, name: &str) -> String;
    fn compare(&self, a: &str, b: &str) -> Option<Ordering>; // None = unparseable
    fn is_prerelease(&self, v: &str) -> bool;
    fn classify(&self, installed: &str, latest: &str) -> Drift;
    fn source(&self) -> Upstream;                         // how "latest" is found, below
}

pub enum Upstream {
    /// One request per package to a registry.
    Registry { fetch: fn(&Http, &str) -> BoxFuture<'_, Result<Releases, FetchError>>, limit: Limit },
    /// Host candidate first, then the source's repo indexes.
    RepoIndex { index_urls: IndexUrls, fetch_index: FetchIndex, limit: Limit },
}
```

All ecosystems are registered in one slice in `ecosystem/mod.rs`. Adding an ecosystem means one module (version rules plus lookup) and one line in that slice, with no change to ingest, drift, rules, alerts, the API or the UI. The UI shows ecosystem IDs and labels from `GET /api/v1/ecosystems`.

Version comparison is implemented in-house for Debian, apk and PEP 440: each is a contained grammar of 100–250 lines with exhaustive tests. The `semver` crate covers npm, Go and Cargo.

### 8.3 Registry resolution (L1, L2, L3, L7, L8)

A background loop wakes every `resolver.interval` (default 30 min), or when ingest signals new packages:

1. Select packages that are referenced by at least one installed row, belong to a `Registry` ecosystem, and have `next_check_at <= now`. Never-checked packages come first.
2. Fetch them, respecting per-registry limits. Each registry has a **token bucket** (requests per second) and a **semaphore** (concurrency). Both are about 20 lines on `tokio::time` and `tokio::sync::Semaphore`, with no extra crate. Requests carry `If-None-Match` with the stored `etag`.

   | Registry | Endpoint | Default limit |
   | --- | --- | --- |
   | PyPI | `GET https://pypi.org/pypi/{name}/json` (releases, upload times, `yanked`, per-file `requires_python`) | 10 rps, 4 concurrent |
   | npm | `GET https://registry.npmjs.org/{name}` (full packument, deserialized into a struct that keeps only `versions` keys with `deprecated`, `time` and `dist-tags`; other values are skipped with `IgnoredAny`; body cap 32 MB) | 10 rps, 4 concurrent |
   | Go | `GET https://proxy.golang.org/{module}/@v/list`, plus `/@latest` and `/@v/{v}.info` for dates of only the versions shown | 10 rps, 4 concurrent |
   | crates.io | sparse index `https://index.crates.io/…` for versions and yanked; `GET /api/v1/crates/{name}` for dates | index 10 rps; API 1 rps, 1 concurrent (crates.io policy) |

3. Store `Releases` in `upstream.releases` as compact JSON: an ascending list of `[version, released_at | null, flags]`, where flags are pre-release, yanked, deprecated and `requires_python`. Add `latest_tag` where the registry has its own "latest" pointer (npm `dist-tags.latest`, Go `@latest`), the `etag`, and `status`.
4. Schedule the next check: success → `next_check_at = now + cache_ttl` (default 12 h). 404 → `status = not_found`, retry after `cache_ttl`. Other errors → `status = error`, keep the previous releases (L8), retry after `min(cache_ttl, 15 min × 2^failures)`.
5. After each batch of up to 50 packages: `drift::recompute(Packages(ids))`, then alert evaluation for the changed gaps.

Every outbound request sends `User-Agent: priscus/<version> (+<resolver.contact>)`. `resolver.contact` is a configurable URL or address and empty by default; crates.io requires it. `HTTPS_PROXY` is honored.

### 8.4 System package resolution (L4)

- **Host candidate first.** For `deb` sources the agent reports `candidate`, and that is the latest. No mirror is queried.
- **Repo index fallback** for rows without a candidate in sources that report none (most containers, and every `apk` source). A source's reported repos map to index URLs (`dists/<suite>/<component>/binary-<arch>/Packages.{gz,xz}`, read from the suite's `InRelease` or `Release`, gzip preferred because its window is 32 KiB; or `<repo>/<arch>/APKINDEX.tar.gz`), with the arch from the host. A source that reports no repos (distroless) uses its distribution's default archives, derived from the OS `id` and `version_id` (Debian, Ubuntu, Alpine); an unknown distribution resolves nothing and shows `unknown`. Each **index** is fetched once per `cache_ttl`, shared by every source that uses it, with `If-None-Match`, and unpacked while it downloads (`flate2`, `lzma-rust2`, a minimal tar walk). Only the versions of package names some source asked about are stored, and a name the stored answer was not asked about makes the index due again. The latest for a package is the highest version across the source's indexes. Signatures are not verified, and container pinning files are not evaluated; both are documented limitations.

### 8.5 Drift computation (D1–D4, L6, R1–R3)

`drift::recompute(scope)` with `scope ∈ Host(id) | Packages(ids) | All`. It loads the installed rows in scope with their source channel, upstream data and the rules that could apply, computes in Rust, and **writes only rows whose derived values changed**. It returns those rows as changed gaps. Each run is a single transaction; `All` over 20,000 rows takes well under a second.

For each installed row:

1. **Candidate versions.**
   - System: `[candidate]` if present, else the highest version in the source's repo indexes.
   - Registry: releases that are not yanked; not pre-releases unless the installed version is a pre-release or a rule allows them (L2); and for PyPI, those whose `requires_python` admits the source's `channel.python`, as `pip list --outdated` does.
2. **Latest.** For npm and Go, the registry's `latest_tag` when the installed version is a stable release, which matches `npm outdated`. Otherwise the maximum candidate by `compare`.
3. **Rule.** The winning rule for this row, if any (§8.6).
4. **Effective latest.** The latest, or with a pin the highest candidate inside the pin's range.
5. **Derived fields.** `drift = classify(installed, effective latest)`, or `current`/`unknown`. `latest_in_major` is the highest candidate with the installed major, if newer (L6). `releases_behind` is the number of candidates with installed < v ≤ effective latest, and only where a version list exists (D2); it is NULL for system packages. `behind_since` is the release date of the first newer candidate (D4); where there are no dates it is the first time the server saw the gap.
6. **Counted.** `counted = drift ∈ {patch, minor, major} AND effect ∉ {ignore, snooze} AND direct IS NOT false`. Transitive npm and Cargo dependencies are stored and browsable but are not counted or alerted on by default. That matches `npm outdated` and keeps a large `node_modules` tree from drowning everything else.

Rollups (D3) are **not materialized**. Overview and host lists run `GROUP BY` over `installed` filtered by `counted`, joined to visible hosts. At the 20,000-row scale target this takes milliseconds. A cache table is added only if profiling ever shows it is needed.

`recompute(All)` also runs hourly, which makes snoozes expire on time without a separate mechanism (R3).

### 8.6 Rules (R1–R4)

A rule targets one package `(ecosystem, name)` at one scope. It records author, time and an optional reason (R4).

| Scope | Applies to |
| --- | --- |
| `owned` ("package level") | That package on every host the author owns |
| `environment` | Hosts in that environment that the author owns |
| `host` | One host (the author must be an owner) |
| `source` | One source on one host (the author must be an owner) |

The author must own the hosts a rule affects. This is checked when the rule is created and re-evaluated on every recompute, so a rule stops applying to a host whose owners no longer include its author. Once applied, a rule affects everyone who sees the host.

| Kind | Fields | Effect |
| --- | --- | --- |
| `ignore` | `classes` (optional set, for example `["major"]` for "ignore majors for django") | Row hidden from counts and alerts when its class is in `classes` (or always). Shown greyed with the rule. |
| `pin` | `range` such as `3.*` or `3.1.*`, interpreted with the ecosystem's components | Effective latest = highest version in range. Newer versions outside the range are shown as "available" but not counted. |
| `snooze` | `until` (date) and/or `until_latest` (latest at snooze time) | Hidden until the date passes or a different latest appears. Expired snoozes stay listed for 30 days, then housekeeping deletes them. |

Precedence when several rules match a row: the most specific scope wins (`source` > `host` > `environment` > `owned`). Within a scope, `ignore` > `pin` > `snooze`. The winning rule's ID and effect are stored on the row, so the UI shows *which* rule hid something.

### 8.7 Alerts (N1–N8)

**Alert rule** fields: hosts (`visible`, `mine` or `chosen`, where `chosen` lists hosts and/or environments), `ecosystems` and `packages` (empty means all), `min_drift`, `include_stale`, `timing` (`immediate`, `daily`, `weekly`), `layout` (`host`, `package`), `muted_until`.

**Matching** happens after each recompute, and for stale hosts every 15 minutes. Each counted gap or stale episode that matches a rule is inserted with `INSERT OR IGNORE` into `alert_items (rule_id, gap_key)`. The primary key is what makes "once per gap, never repeated" hold (N4). The user's visibility is checked at matching time **and again at send time** (N5).

**Baselines.** When a rule is created or edited, and while it is muted, every gap that currently matches is inserted as `suppressed`. A rule announces only *new* drift and never floods the user with the existing backlog. The preview (N7) shows that backlog, using the same matcher read-only.

**Delivery.** A minute-loop takes unsent items and does one of the following:

- `immediate`: items older than 60 s are coalesced per rule, so one report produces one email, not forty.
- `daily` / `weekly`: rules whose `next_send_at` has passed. That time is computed from the user's time zone and the server's `digest.hour` (default 08:00) and `digest.weekday` (default Monday).

Before rendering, items are re-checked to be still open and still visible. Resolved gaps are dropped quietly. The email is rendered (`askama` templates, text and HTML, grouped by host or by package), queued in `outbox`, and the items are marked sent.

**Channels.** The outbox worker delivers through:

```rust
pub trait Channel: Send + Sync {
    fn id(&self) -> &'static str;                       // "email"
    fn send<'a>(&'a self, to: &'a str, msg: &'a Message) -> BoxFuture<'a, Result<(), SendError>>;
}
```

Email uses `lettre` over SMTP. Failures retry with backoff (1 min doubling to 6 h, giving up after 24 h, with the error stored and shown in the server status). Adding webhook or chat later (N9) means one `Channel` implementation plus a per-rule channel field.

**Starter rule**: created with every new user, as listed in §2.

### 8.8 Background jobs

All jobs are `tokio` tasks in the same process. Each records its last run, duration and error in `server_state` for the status page.

| Job | Every | Work |
| --- | --- | --- |
| resolver | 30 min + on new packages | §8.3, §8.4 |
| drift-all | 1 h | `recompute(All)`: snooze expiry, safety net |
| stale-check | 15 min | Stale episodes → alert matching |
| alert-dispatch | 1 min | §8.7 delivery |
| outbox | 1 min | Send pending mail |
| housekeeping | daily 03:00 UTC | In batches of 500 rows per write transaction: delete changes older than `retention.changes` (default 365 d), expired sessions, expired invite and reset links, outbox rows older than 30 d (sent or given up), repo-index entries no source without candidates asks for, upstream rows and packages nothing references; then `PRAGMA optimize`. Not yet done: alert items for vanished gaps, empty environments, expired snoozes older than 30 d |

---

## 9. Data model

The authoritative schema is `crates/server/migrations/0001_init.sql`, and this section mirrors it. Booleans are `INTEGER` 0/1, times are Unix seconds, and JSON columns hold small documents that SQLite never queries into.

```sql
CREATE TABLE users (
  id            INTEGER PRIMARY KEY,
  email         TEXT NOT NULL UNIQUE COLLATE NOCASE,
  name          TEXT NOT NULL,
  password_hash TEXT,                       -- NULL until the invite is accepted
  is_admin      INTEGER NOT NULL DEFAULT 0,
  time_zone     TEXT NOT NULL DEFAULT 'UTC',
  created_at    INTEGER NOT NULL,
  disabled_at   INTEGER
);

CREATE TABLE sessions (
  token_hash BLOB PRIMARY KEY,              -- SHA-256 of the cookie value
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE user_tokens (                  -- personal API tokens, invite and reset links
  id           INTEGER PRIMARY KEY,
  user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  purpose      TEXT NOT NULL CHECK (purpose IN ('api', 'invite', 'reset')),
  name         TEXT,
  token_hash   BLOB NOT NULL UNIQUE,
  created_at   INTEGER NOT NULL,
  expires_at   INTEGER,
  last_used_at INTEGER
);

CREATE TABLE environments (
  id   INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE
);

CREATE TABLE hosts (
  id                  INTEGER PRIMARY KEY,
  name                TEXT NOT NULL UNIQUE,
  access              TEXT NOT NULL CHECK (access IN ('owned', 'public')),
  token_hash          BLOB UNIQUE,          -- NULL = revoked
  environment_id      INTEGER REFERENCES environments(id),
  created_by          INTEGER REFERENCES users(id) ON DELETE SET NULL,
  created_at          INTEGER NOT NULL,
  last_report_at      INTEGER,              -- server receive time
  report_generated_at INTEGER,              -- agent time, for ordering
  hostname TEXT, arch TEXT, os_id TEXT, os_version TEXT, os_name TEXT,
  kernel_running TEXT, kernel_latest TEXT, reboot_required INTEGER,
  agent_version TEXT, report_format INTEGER,
  errors TEXT                               -- JSON: collector-level errors of the last report
);

CREATE TABLE host_owners (
  host_id INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
  user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  PRIMARY KEY (host_id, user_id)
) WITHOUT ROWID;
CREATE INDEX host_owners_user ON host_owners(user_id);

CREATE TABLE sources (
  id            INTEGER PRIMARY KEY,
  host_id       INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
  kind          TEXT NOT NULL CHECK (kind IN ('system', 'app', 'container')),
  ecosystem     TEXT NOT NULL,
  container     TEXT NOT NULL DEFAULT '',
  location      TEXT NOT NULL,
  app           TEXT,                       -- app directory for display/grouping
  read_from     TEXT NOT NULL,
  channel       TEXT,                       -- JSON from the report
  container_image TEXT,
  error         TEXT,
  first_seen_at INTEGER NOT NULL,
  last_seen_at  INTEGER NOT NULL,
  UNIQUE (host_id, kind, ecosystem, container, location)
);

CREATE TABLE packages (
  id        INTEGER PRIMARY KEY,
  ecosystem TEXT NOT NULL,
  name      TEXT NOT NULL,
  UNIQUE (ecosystem, name)
);

CREATE TABLE upstream (
  package_id    INTEGER PRIMARY KEY REFERENCES packages(id) ON DELETE CASCADE,
  status        TEXT NOT NULL CHECK (status IN ('ok', 'not_found', 'error')),
  error         TEXT,
  releases      TEXT,                       -- JSON [[version, released_at|null, flags], …] ascending
  latest_tag    TEXT,
  deprecated    TEXT,
  etag          TEXT,
  ok_at         INTEGER,                    -- last successful answer (L8 "age")
  checked_at    INTEGER NOT NULL,
  next_check_at INTEGER NOT NULL,
  failures      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX upstream_due ON upstream(next_check_at);

CREATE TABLE repo_indexes (
  id         INTEGER PRIMARY KEY,
  ecosystem  TEXT NOT NULL,
  url        TEXT NOT NULL UNIQUE,
  status     TEXT NOT NULL CHECK (status IN ('ok', 'not_found', 'error')),
  error      TEXT,
  etag       TEXT,
  fetched_at INTEGER,
  next_check_at INTEGER NOT NULL,
  failures   INTEGER NOT NULL DEFAULT 0
);
-- Only the packages some source asked about are kept. A NULL version records that the index
-- was searched for the name and does not list it, so a new name is the only reason to refetch.
CREATE TABLE repo_index_entries (
  index_id INTEGER NOT NULL REFERENCES repo_indexes(id) ON DELETE CASCADE,
  name     TEXT NOT NULL,
  version  TEXT,
  PRIMARY KEY (index_id, name)
) WITHOUT ROWID;

CREATE TABLE rules (
  id             INTEGER PRIMARY KEY,
  kind           TEXT NOT NULL CHECK (kind IN ('ignore', 'pin', 'snooze')),
  ecosystem      TEXT NOT NULL,
  package        TEXT NOT NULL,             -- normalized name
  scope          TEXT NOT NULL CHECK (scope IN ('owned', 'environment', 'host', 'source')),
  environment_id INTEGER REFERENCES environments(id) ON DELETE CASCADE,
  host_id        INTEGER REFERENCES hosts(id) ON DELETE CASCADE,
  source_id      INTEGER REFERENCES sources(id) ON DELETE CASCADE,
  classes        TEXT,                      -- ignore: JSON array, NULL = all
  range          TEXT,                      -- pin
  allow_prerelease INTEGER NOT NULL DEFAULT 0,
  until          INTEGER,                   -- snooze
  until_latest   TEXT,                      -- snooze
  reason         TEXT,
  author_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at     INTEGER NOT NULL
);
CREATE INDEX rules_package ON rules(ecosystem, package);

CREATE TABLE installed (
  id              INTEGER PRIMARY KEY,
  source_id       INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
  package_id      INTEGER NOT NULL REFERENCES packages(id),
  version         TEXT NOT NULL,
  candidate       TEXT,
  repo            TEXT,
  direct          INTEGER,                  -- NULL = not applicable
  first_seen_at   INTEGER NOT NULL,
  -- derived by drift::recompute
  latest          TEXT,
  latest_in_major TEXT,
  releases_behind INTEGER,
  drift           TEXT NOT NULL DEFAULT 'unknown'
                  CHECK (drift IN ('current', 'patch', 'minor', 'major', 'unknown')),
  behind_since    INTEGER,
  rule_id         INTEGER REFERENCES rules(id) ON DELETE SET NULL,
  effect          TEXT CHECK (effect IN ('ignore', 'pin', 'snooze')),
  counted         INTEGER NOT NULL DEFAULT 0,
  UNIQUE (source_id, package_id, version)
);
CREATE INDEX installed_package ON installed(package_id);

CREATE TABLE changes (
  id           INTEGER PRIMARY KEY,
  host_id      INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
  at           INTEGER NOT NULL,
  source_label TEXT NOT NULL,               -- survives source deletion
  ecosystem    TEXT NOT NULL,
  package_id   INTEGER REFERENCES packages(id),
  kind         TEXT NOT NULL CHECK (kind IN
               ('added', 'removed', 'upgraded', 'downgraded', 'source_added', 'source_removed')),
  from_version TEXT,
  to_version   TEXT
);
CREATE INDEX changes_host_at ON changes(host_id, at);
CREATE INDEX changes_package_at ON changes(package_id, at);
CREATE INDEX changes_at ON changes(at);

CREATE TABLE alert_rules (
  id            INTEGER PRIMARY KEY,
  user_id       INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  name          TEXT NOT NULL,
  hosts         TEXT NOT NULL CHECK (hosts IN ('visible', 'mine', 'chosen')),
  ecosystems    TEXT,                       -- JSON array, NULL = all
  packages      TEXT,                       -- JSON array of "ecosystem:name", NULL = all
  min_drift     TEXT NOT NULL CHECK (min_drift IN ('patch', 'minor', 'major')),
  include_stale INTEGER NOT NULL,
  timing        TEXT NOT NULL CHECK (timing IN ('immediate', 'daily', 'weekly')),
  layout        TEXT NOT NULL CHECK (layout IN ('host', 'package')),
  muted_until   INTEGER,
  next_send_at  INTEGER,
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER NOT NULL
);
CREATE TABLE alert_rule_targets (
  rule_id        INTEGER NOT NULL REFERENCES alert_rules(id) ON DELETE CASCADE,
  host_id        INTEGER REFERENCES hosts(id) ON DELETE CASCADE,
  environment_id INTEGER REFERENCES environments(id) ON DELETE CASCADE,
  CHECK ((host_id IS NULL) <> (environment_id IS NULL))
);
CREATE TABLE alert_items (
  rule_id    INTEGER NOT NULL REFERENCES alert_rules(id) ON DELETE CASCADE,
  gap_key    TEXT NOT NULL,                 -- "d:<source>:<package>:<version>:<class>" | "s:<host>:<last_report_at>"
  host_id    INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
  installed_id INTEGER REFERENCES installed(id) ON DELETE SET NULL,
  matched_at INTEGER NOT NULL,
  sent_at    INTEGER,
  suppressed INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (rule_id, gap_key)
) WITHOUT ROWID;
CREATE INDEX alert_items_unsent ON alert_items(rule_id) WHERE sent_at IS NULL AND suppressed = 0;

CREATE TABLE outbox (
  id              INTEGER PRIMARY KEY,
  channel         TEXT NOT NULL,
  recipient       TEXT NOT NULL,
  subject         TEXT NOT NULL,
  body_text       TEXT NOT NULL,
  body_html       TEXT,
  created_at      INTEGER NOT NULL,
  attempts        INTEGER NOT NULL DEFAULT 0,
  next_attempt_at INTEGER NOT NULL,
  sent_at         INTEGER,
  error           TEXT
);

CREATE TABLE server_state (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL                       -- JSON: job status, etc.
) WITHOUT ROWID;
```

**Sizing at the scale target** (50 hosts, 20,000 entries): `installed` ≈ 4 MB; `upstream` ≈ 30–60 MB (npm packuments trimmed to versions, dates and flags); `changes` for one year ≈ 10–40 MB; repo indexes ≈ 10 MB. The total stays under 200 MB, well inside 10 GB.

### 9.1 Visibility in SQL

Every host-scoped query joins through one fragment produced by `Viewer`:

```sql
-- :viewer is the user id
h.id IN (SELECT id FROM hosts WHERE access = 'public'
         UNION SELECT host_id FROM host_owners WHERE user_id = :viewer)
```

Rust enforces it structurally:

- `Viewer` can be constructed only by the auth extractor (from a session or API token) and by the alert engine (for the rule's owner).
- Every query function that returns host data takes `&Viewer` as its first argument. No function returns host data without one.
- Admins get no bypass. Admin powers are user management, orphan-host reassignment and server status, nothing else.
- A host the viewer can't see returns **404**, identical to a missing host.

Owner-only actions (rules, owners, access, tokens, delete) go through `Viewer::owns(host_id)`.

---

## 10. HTTP API (`/api/v1`)

### 10.1 Conventions

- JSON in and out. Errors look like `{"error": {"code": "not_found", "message": "…"}}`, with codes `bad_request`, `unauthorized`, `forbidden`, `not_found`, `conflict`, `too_large`, `unsupported_format`, `rate_limited` and `internal`.
- Authentication, in order: `Authorization: Bearer prs_u_…` (personal API token), `Authorization: Bearer prs_h_…` (host token, **only** valid on `POST /reports`), then the session cookie `__Host-priscus` (or `priscus` without TLS).
- Requests that change state require `Content-Type: application/json` and, for sessions, an `Origin` matching `public_url`. Together with `SameSite=Strict` cookies this is the CSRF defense; no token dance is needed.
- Lists the browser filters (host packages, rules, alert rules) are returned whole. Unbounded lists (changes, package search) are paginated with `?limit=&cursor=`, where the cursor is opaque. Times are RFC 3339 UTC strings.
- API response types are Rust structs that derive `ts_rs::TS`. A test exports them to `web/src/lib/api/types.gen.ts`, and CI fails if the committed file differs. Client and server share one definition.

### 10.2 Endpoints

| Method & path | Purpose | Auth | Req |
| --- | --- | --- | --- |
| `POST /reports` | Submit a report | host token | A3 |
| `POST /auth/login` · `POST /auth/logout` | Session login (rate-limited) and logout | — / session | P1 |
| `POST /auth/invite/accept` · `POST /auth/reset` · `POST /auth/reset/confirm` | Set a password from an invite; reset a password | link token | P1 |
| `GET /me` · `PATCH /me` | Profile, time zone, password | session/API | |
| `GET /me/tokens` · `POST /me/tokens` · `DELETE /me/tokens/{id}` | Personal API tokens | session | |
| `GET /ecosystems` | IDs and labels | any user | |
| `GET /environments` | Environments with at least one visible host | user | U4 |
| `GET /overview?…filters` | Totals by class, worst hosts, stale hosts, recent changes | user | U1, U5 |
| `GET /hosts?…filters` | Visible hosts with rollups, staleness, access relation (`mine`, `co-owned`, `public`) | user | U1, U4 |
| `POST /hosts` | Enroll: name, owners, access → host + **token shown once** + install command | session | U8 |
| `GET /hosts/{id}` · `PATCH /hosts/{id}` · `DELETE /hosts/{id}` | Detail; rename or change access; delete (owners) | user / owner | U2, P2 |
| `PUT /hosts/{id}/owners` | Replace the owner list (at least one owner) | owner, session | P2 |
| `POST /hosts/{id}/token` · `DELETE /hosts/{id}/token` | Rotate (new token shown once) / revoke | owner, session | P4 |
| `GET /hosts/{id}/packages` | Every source and installed row on the host | user | U2 |
| `GET /packages?q=&environment=&access=&ecosystem=&drift=&limit=&cursor=` | Package search with per-package rollups | user | U3, U4 |
| `GET /packages/{ecosystem}/{name}` | One package across visible hosts + upstream info | user | U3, L6–L8 |
| `GET /changes?host=&package=&since=&cursor=` | Change timeline | user | U6 |
| `GET /rules` · `POST /rules` · `PATCH /rules/{id}` · `DELETE /rules/{id}` | Rules on visible hosts; write requires owning the affected hosts | user / owner | R1–R4, U7 |
| `GET /alert-rules` · `POST` · `PATCH /{id}` · `DELETE /{id}` | The caller's own alert rules | user | N1–N8 |
| `POST /alert-rules/preview` | Current gaps a draft rule would match | user | N7 |
| `GET /export?format=csv\|json&…filters` | Current visible state | user | U9 |
| `GET /status` | Server job status, resolver errors per registry, outbox depth | user | Obs. |
| `GET/POST/PATCH/DELETE /admin/users…` · `PUT /admin/hosts/{id}/owners` | User admin; reassign orphan hosts | admin, session | |
| `GET /healthz` (outside `/api`) | `200 ok` when the DB answers | none | Obs. |

Host enrollment, revocation, owners and admin endpoints refuse personal API tokens (spec: "Enroll and revoke hosts — Dashboard, user session"). `healthz` can be bound to a separate `health_listen` address so it is reachable only from inside the network.

### 10.3 Example: `GET /hosts/{id}/packages`

```jsonc
{
  "host": { "id": 7, "name": "web-01", "environment": "cloud", "access": "owned", "relation": "mine",
            "last_report_at": "2026-12-06T10:15:02Z", "stale": false, "reboot_required": true },
  "sources": [{
    "id": 31, "kind": "app", "ecosystem": "pypi", "container": null, "app": "/srv/blog",
    "location": "/srv/blog/.venv/lib/python3.12/site-packages", "error": null,
    "counts": { "current": 41, "patch": 3, "minor": 1, "major": 1, "unknown": 0 },
    "packages": [{
      "installed_id": 9912, "name": "flask", "version": "3.0.2",
      "latest": "4.1.0", "latest_in_major": "3.0.9", "drift": "major", "releases_behind": 9,
      "behind_since": "2025-11-02T00:00:00Z", "direct": null,
      "rule": { "id": 4, "effect": { "kind": "pin", "range": "3.*" }, "reason": "stay on 3.x" }, "counted": true,
      "upstream": { "status": "ok", "checked_at": "2026-12-06T09:00:00Z" }
    }]
  }]
}
```

---

## 11. Dashboard (`web/`)

- **Stack**: SvelteKit with `adapter-static` (SPA fallback `index.html`), Svelte 5, TypeScript strict, Vite. Plain CSS with custom properties for theming (light and dark), no UI framework. Charts are small hand-written SVG components (stacked drift bars and sparklines); a charting library is added only if a view really needs one.
- **Routes**:

  | Route | View |
  | --- | --- |
  | `/` | Overview |
  | `/hosts` | Host list |
  | `/hosts/[id]` | Host |
  | `/packages` | Package search |
  | `/packages/[ecosystem]/[...name]` | Package (scoped npm names contain `/`) |
  | `/changes` | Changes timeline |
  | `/rules` | Rules |
  | `/alerts` | My alerts |
  | `/settings` | Account and personal tokens |
  | `/settings/hosts` | Enrollment, owners and access |
  | `/admin` | Users |
  | `/login`, `/invite/[token]`, `/reset/[token]` | Login, invite and reset pages |
- **Data**: one typed `api.ts` fetch wrapper (generated types, error mapping, 401 → `/login?next=`). Filters live in the URL query string, so every view is linkable and the back button works. The host view loads the whole host once and does filtering, sorting, grouping and search client-side, with a virtualized list above about 500 rows.
- **Time**: the API returns UTC; the UI formats in the browser's time zone (`Intl`). The profile time zone is used for digest scheduling and email dates.
- **Build output** goes to `web/build/`, which `crates/server/build.rs` precompresses (brotli and gzip) and embeds with `include_bytes!` through a generated asset table. Hashed assets are served with `Cache-Control: immutable` and `index.html` with `no-cache`. Strict CSP: `default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; frame-ancestors 'none'`.
- **Budget**: initial JS ≤ 120 KB gzipped, first meaningful paint < 1 s on a cold load over LAN.

---

## 12. Security model

### 12.1 Credentials

| Credential | Format | Stored as | Lifetime |
| --- | --- | --- | --- |
| Password | user-chosen, ≥ 10 chars | argon2id (m = 19 MiB, t = 2, p = 1) | — |
| Session | 32 random bytes, base64url, in an HttpOnly, Secure, SameSite=Strict cookie (named `__Host-priscus` when `public_url` is https, `Secure` follows `public_url`, not the connection, so it also holds behind a TLS-terminating proxy) | SHA-256 | 30 days sliding, revoked on logout and password change |
| Personal API token | `prs_u_` + 32 random bytes | SHA-256 | until deleted |
| Host token | `prs_h_` + 32 random bytes | SHA-256 | until rotated or revoked |
| Invite / reset link | 32 random bytes | SHA-256 | 72 h / 1 h, single use |

High-entropy tokens use a fast hash: brute force is infeasible, and argon2 on every agent POST would waste CPU on 1 vCPU. Prefixes make leaked tokens greppable by secret scanners.

### 12.2 Threats and answers

| Threat | Answer |
| --- | --- |
| A host token is stolen | It can only overwrite that one host's snapshot. It can't read anything (P3). Owners revoke or rotate it in the UI (P4). |
| A user reads another user's host | `Viewer` on every query, 404 on hidden hosts, re-check at email send time, and a visibility test that walks every route (acceptance check 4). |
| A malicious container misleads the agent | `openat2(RESOLVE_IN_ROOT)`, size limits on every parsed file, no exec into containers, no writes. |
| A malicious report hurts the server | Body (16 MiB) and decompression (64 MiB) limits, count and length limits, ecosystem allow-list, parameterized SQL only, a per-host report rate (burst of 10, then one per 30 s). |
| A host token makes the server fetch internal URLs (SSRF) | Repository URLs come from reports, so the server refuses loopback, private, link-local, unique-local and shared addresses by default: on the resolved address at connect time, on IP literals, and on every redirect (at most 5). `resolver.allow_private_repos` opts in for internal mirrors. Registry hosts are fixed. |
| A user probes which host names exist | Host names are one server-wide namespace (`hosts.name` is `UNIQUE`), so creating or renaming to a taken name answers 409 whether or not the caller can see that host. The same message for both cases means it reveals only that the name is in use, never its owner, access or data. Per-owner names would need a rebuild of `hosts`, which a migration cannot do safely with foreign keys on, so the stance is: names are labels, not secrets. |
| CSRF / XSS | SameSite=Strict, JSON-only mutations with an Origin check on every session-authenticated state change (a route-walking test enforces it), strict CSP (scripts by hash only, `frame-ancestors 'none'`), `nosniff`, `Referrer-Policy: no-referrer`, `Permissions-Policy`, HSTS over https, `Cache-Control: no-store` on API answers, Svelte escaping, no `{@html}` with server data. |
| Credential stuffing | Login rate limit per IP (per /64 for IPv6) and per account (5 failures → exponential delay up to 15 min), the same work for unknown and known emails, length caps on email and password. Behind a reverse proxy the client address comes from `X-Forwarded-For` or `Forwarded` only when the connection is from `trusted_proxies`, read from the right. |
| Server compromise reaches hosts | The server holds no host credentials and has no route to hosts. |

### 12.3 Server privileges

The server runs as the `priscus` system user with systemd hardening: `ProtectSystem=strict`, `ReadWritePaths=/var/lib/priscus`, `PrivateTmp`, `PrivateDevices`, `NoNewPrivileges`, `CapabilityBoundingSet=` (or `CAP_NET_BIND_SERVICE` only if it binds port 443), `ProtectKernel*`, `ProtectControlGroups`, `ProtectProc=invisible`, `RestrictAddressFamilies`, `RestrictNamespaces`, `LockPersonality`, `MemoryDenyWriteExecute` and `SystemCallFilter=@system-service`.

### 12.4 Agent privileges

| Data | Needs |
| --- | --- |
| dpkg status, apt lists, os-release, apk db on the host | an unprivileged user |
| App directories | read access (group membership or `CAP_DAC_READ_SEARCH`) |
| systemd service list | an unprivileged user |
| `/proc/<pid>/exe`, `/proc/<pid>/cwd` of other users' processes | `CAP_SYS_PTRACE` |
| Containers | socket access (`docker` group or rootful Podman socket) + `CAP_SYS_PTRACE` + `CAP_DAC_READ_SEARCH` |

The shipped unit runs as `priscus-agent` with `AmbientCapabilities=CAP_SYS_PTRACE CAP_DAC_READ_SEARCH`, `SupplementaryGroups=docker` (only if the group exists, set by the installer), `ProtectSystem=strict`, `ProtectHome=read-only`, `PrivateTmp`, `PrivateDevices`, `NoNewPrivileges`, `ReadOnlyPaths=/`, `ProtectKernel*`, `ProtectControlGroups`, `RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6`, `RestrictNamespaces`, `LockPersonality`, `MemoryDenyWriteExecute` and `SystemCallFilter=@system-service` (the filter also applies to `systemctl` and `dpkg-query`, which it runs). `/proc` is left fully visible because other users' processes are what it reads. The installer flag `--minimal` drops the capabilities and group, giving host packages and readable apps only. The docs state plainly that the `docker` group is root-equivalent.

---

## 13. Deployment and operations

### 13.1 Server layout

| Path | Contents |
| --- | --- |
| `/usr/local/bin/priscus-server` | the binary |
| `/usr/local/share/priscus/agents/priscus-agent-{x86_64,aarch64}` + `SHA256SUMS` | agent binaries the server hands to hosts |
| `/etc/priscus/server.toml` | configuration (0640 root:priscus) |
| `/var/lib/priscus/priscus.db` | all state |
| `/etc/systemd/system/priscus-server.service` | unit |

```toml
listen = "0.0.0.0:8443"
public_url = "https://priscus.internal:8443"
data_dir = "/var/lib/priscus"
# health_listen = "127.0.0.1:9090"
# trusted_proxies = ["127.0.0.1"]   # reverse proxies whose X-Forwarded-For is believed

[tls]                     # omit when behind a reverse proxy
cert = "/etc/priscus/tls/cert.pem"
key  = "/etc/priscus/tls/key.pem"

[resolver]
interval = "30m"
cache_ttl = "12h"
contact = ""              # URL or address for registry User-Agents
# allow_private_repos = true   # let the server fetch from private addresses (internal mirrors)
[resolver.limits]
npm = { rps = 10, concurrency = 4 }
crates_api = { rps = 1, concurrency = 1 }

[hosts]
stale_after = "24h"

[retention]
changes = "365d"

[digest]
hour = 8
weekday = "mon"

[smtp]
host = "smtp.example.com"
port = 587
security = "starttls"     # starttls | tls | none (none only for localhost)
username = "priscus"
password_file = "/etc/priscus/smtp-password"
from = "Priscus <priscus@example.com>"

[runtime]
worker_threads = 2
log_format = "text"       # text | json
```

A running server can also be a container image (`FROM scratch` + the binary + CA certs), with `/etc/priscus` and `/var/lib/priscus` as volumes. That is the same binary and the same files.

### 13.2 Procedures

- **Install** (one documented procedure): `curl … | sudo sh` runs `install-server.sh`, which creates the user and directories, installs the binary, agents and unit, writes a starter config, then runs `priscus-server user add --admin <email>` and starts the service.
- **Upgrade**: replace the binary and agents, then `systemctl restart priscus-server`. Migrations run automatically after the pre-migration backup (§7.2).
- **Backup**: `priscus-server backup /path/priscus-YYYYMMDD.db` (online, `VACUUM INTO`) plus a copy of `/etc/priscus/`. That is everything (acceptance check 9).
- **Restore**: stop, put the file back as `priscus.db`, restore `/etc/priscus/`, start.
- **Agent install** (U8): the enrollment dialog shows
  `curl -fsSL https://priscus.internal/install-agent.sh | sudo sh -s -- --token prs_h_… --environment cloud`.
  The script detects the architecture, downloads the agent **from the Priscus server** (hosts need no internet access), verifies the SHA-256, creates `priscus-agent`, writes the config and token (0640), installs the unit and timer, and runs once. Flags: `--minimal`, `--ca-file`, `--apps /srv/a,/srv/b`. The `.deb` is the alternative for fleets with config management.

### 13.3 Observability

- Logs are structured `key=value` lines on stdout (journald), or JSON with `log_format = "json"`. Server: `tracing` + `tracing-subscriber`. Agent: a single small logging macro writing to stderr, no framework.
- `GET /healthz` checks the DB round-trip. `GET /api/v1/status` and the UI footer show the last run of every job, resolver failures per registry, the number of packages in `error`, and the outbox backlog.

---

## 14. Performance and footprint budgets

| Item | Target | Hard limit (spec) |
| --- | --- | --- |
| Server RSS, idle | ≤ 40 MB | — |
| Server RSS, during resolution and ingest | ≤ 120 MB | fits 1 GB with room for the OS |
| Server binary incl. SPA | ≤ 20 MB | — |
| Report ingest, 5,000 entries | ≤ 300 ms | — |
| Any dashboard API call at 50 hosts / 20,000 entries | p95 ≤ 100 ms | "without slowing down" |
| Agent run | ≤ 10 s, ≤ 30 MB own RSS | 30 s, 50 MB |
| Upstream requests | 1 per distinct package per `cache_ttl` | same |

Benchmarks for ingest and the main API queries run against a generated 50-host / 20,000-entry database in CI (implementation plan, §6).

---

## 15. Extension points

These are the only plug-in seams, as the spec requires. Everything else is plain code.

| To add | Touch |
| --- | --- |
| An ecosystem | `crates/agent/src/<system or apps>/<eco>.rs` + one line in the agent registry; `crates/server/src/ecosystem/<eco>.rs` + one line in the server registry; fixtures and tests. |
| An alert channel | `crates/server/src/mail.rs` (or a sibling module) with one `Channel` implementation + registration; a `channel` field on alert rules; one UI select. |

---

## 16. Deliberately not built

- No plugin loading, no scripting, no generic job queue, no ORM, no GraphQL, no WebSockets (the UI refreshes on navigation and offers a manual refresh button; data changes every few hours).
- No multi-tenant organizations: one user namespace per server.
- No server-side rendering of the dashboard.
- No agent auto-update: upgrades go through the same install command or the `.deb`.
- Vulnerability data, image tag tracking, SBOMs: out of scope (spec non-goals).
