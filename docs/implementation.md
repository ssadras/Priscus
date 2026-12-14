# Priscus — Implementation Plan

Status: approved plan · Dec 2026
Read first: [Project Specification](../Project%20Specification.md), [Architecture](architecture.md) and [Coding Guidelines](coding-guidelines.md).

This document says **how** Priscus is built and **in what order**: repository layout, toolchain, dependencies, coding patterns, testing, CI and release, the four delivery phases with their work packages and gates, and a traceability matrix from every requirement to its phase, module and test. Developers pick work from §8 and follow §2–§7 while doing it.

---

## 1. Ground rules

1. **Architecture first.** If a task needs something the architecture doesn't describe (a new table, endpoint, dependency or report field), update `docs/architecture.md` in the same PR. Reviewers reject drift between code and design.
2. **The [Coding Guidelines](coding-guidelines.md) are binding.** They expand the spec's code standards: human-like, concise, exact and extendable code; no speculative abstractions; comments explain why. The only trait-based seams are `Ecosystem`, the agent collector traits and `Channel`.
3. **Footprint is a feature.** A PR that adds a dependency, a background task or a cache states its memory and binary-size cost in the description. CI enforces the budgets in §6.6.
4. **Requirement IDs everywhere.** PR titles or descriptions name the requirement IDs they implement (`R2: pin rules`). Tests that prove a requirement mention its ID in their name or module (`fn r3_snooze_returns_when_newer_version_appears()`).
5. **Phases are ordered, not dated.** A phase starts when the previous gate passes. Work inside a phase may run in parallel where §8 allows it.

---

## 2. Repository layout

```
priscus/
├── Cargo.toml                  # workspace: members, shared profiles and lints
├── Cargo.lock
├── rust-toolchain.toml         # pinned stable toolchain + rustfmt, clippy, musl targets
├── deny.toml                   # cargo-deny: licenses and duplicate deps
├── crates/
│   ├── report/                 # priscus-report: wire types, FORMAT
│   │   └── src/lib.rs
│   ├── agent/                  # priscus-agent binary
│   │   ├── src/
│   │   │   ├── main.rs         # CLI: run [--print], check, version
│   │   │   ├── config.rs
│   │   │   ├── log.rs          # one small logging macro (key=value to stderr)
│   │   │   ├── root.rs         # Root: openat2 RESOLVE_IN_ROOT + fallback
│   │   │   ├── send.rs         # HTTPS POST with retries
│   │   │   ├── host.rs         # os-release, kernel, reboot flag
│   │   │   ├── system/         # SystemCollector impls
│   │   │   │   ├── mod.rs      # trait + registry
│   │   │   │   ├── dpkg.rs     # status parser
│   │   │   │   ├── apt.rs      # candidates from /var/lib/apt/lists (apt/: lists, Release, pins), sources.list parsing
│   │   │   │   ├── debversion.rs # Debian version ordering (a copy: the agent must not use the server)
│   │   │   │   └── apk.rs
│   │   │   ├── apps/           # AppCollector impls + discovery
│   │   │   │   ├── mod.rs      # trait + registry + AppCandidate
│   │   │   │   ├── discover.rs # config paths, systemd, (P3) processes and roots
│   │   │   │   ├── systemd.rs  # systemctl show parsing, dpkg-query -S exclusion
│   │   │   │   ├── python.rs
│   │   │   │   ├── node.rs
│   │   │   │   ├── gobin.rs    # P3
│   │   │   │   └── rustbin.rs  # P3
│   │   │   └── containers/
│   │   │       ├── mod.rs      # list, then collect each through a container Root
│   │   │       └── runtime.rs  # HTTP/1.0 over Unix socket (Docker/Podman API)
│   │   └── tests/              # collector tests against testdata/
│   └── server/                 # priscus-server binary (+ lib target for integration tests)
│       ├── build.rs            # embed and precompress web/build
│       ├── migrations/         # 0001_init.sql, 0002_….sql
│       ├── templates/          # askama email templates
│       ├── src/
│       │   ├── main.rs
│       │   ├── lib.rs          # app(state) -> Router, used by main and tests
│       │   ├── config.rs
│       │   ├── db/{mod.rs,migrate.rs}
│       │   ├── auth/{mod.rs,password.rs,session.rs,token.rs,viewer.rs}
│       │   ├── api/{mod.rs,error.rs,reports.rs,auth.rs,me.rs,hosts.rs,packages.rs,
│       │   │        changes.rs,rules.rs,alert_rules.rs,admin.rs,status.rs,export.rs}
│       │   ├── ingest.rs
│       │   ├── ecosystem/
│       │   │   ├── mod.rs      # trait, Drift, Releases, registry slice
│       │   │   ├── deb.rs  apk.rs  pypi.rs  npm.rs  go.rs  cargo.rs
│       │   │   └── pep440.rs   # shared by pypi only; lives here because it is big
│       │   ├── resolve.rs
│       │   ├── drift.rs
│       │   ├── rules.rs
│       │   ├── alerts.rs
│       │   ├── mail.rs
│       │   ├── jobs.rs
│       │   └── assets.rs
│       └── tests/              # HTTP-level integration tests
├── web/                        # SvelteKit SPA
│   ├── package.json  svelte.config.js  vite.config.ts  tsconfig.json
│   ├── src/
│   │   ├── lib/api/{client.ts,types.gen.ts}
│   │   ├── lib/components/     # DriftBar, DriftBadge, PackageTable, Filters, …
│   │   ├── lib/format.ts       # dates, version gaps, counts
│   │   └── routes/             # see architecture §11
│   └── tests/                  # vitest unit + playwright e2e
├── testdata/                   # real sample files, shared by agent and server tests
│   ├── dpkg/                   # status files from Debian 12/13, Ubuntu 24.04
│   ├── apt/                    # trimmed Ubuntu apt tree (lists, preferences, dpkg status) + sources files
│   ├── apk/                    # installed db + APKINDEX samples
│   ├── python/                 # venv trees with dist-info / egg-info / INSTALLER variants
│   ├── node/                   # node_modules trees (npm, nested, scoped, pnpm)
│   ├── gobin/  rustbin/        # tiny prebuilt binaries with build info (P3)
│   ├── registry/               # recorded PyPI / npm / Go / crates responses
│   ├── versions/               # comparison vectors per ecosystem (CSV)
│   └── reports/                # example reports, v1
├── deploy/
│   ├── install-server.sh
│   ├── install-agent.sh        # served by the server at /install-agent.sh
│   ├── systemd/{priscus-server.service,priscus-agent.service,priscus-agent.timer}
│   ├── server.example.toml  agent.example.toml
│   └── Containerfile           # optional FROM scratch server image
├── scripts/
│   ├── acceptance/             # real-host comparisons (apt/pip/npm), restore check
│   └── bench/                  # 50-host/20k-entry DB generator, footprint runner
└── docs/
    ├── architecture.md  implementation.md  coding-guidelines.md
    └── operations.md           # written in Phase 2: install, upgrade, backup, restore
```

Each of `crates/agent`, `crates/server` and `web` has a short `README.md` (what it does, how to run it, how to configure it), as the spec requires.

---

## 3. Toolchain

| Area | Choice |
| --- | --- |
| Rust | Stable, pinned in `rust-toolchain.toml` (bumped deliberately, about once a quarter). Edition 2024. |
| Targets | `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` (release); host target for development |
| Cross builds | `cargo zigbuild` in CI (no Docker-in-Docker) |
| Rust format / lint | `rustfmt` (default config) · `clippy -D warnings` with workspace lints `clippy::pedantic` off, plus a short allow-list in `Cargo.toml` `[workspace.lints]` |
| Dependency hygiene | `cargo-deny` (dependency licenses: MIT, Apache-2.0, BSD, ISC, Zlib, Unicode and the others listed in `deny.toml`, all compatible with Priscus's AGPL-3.0-only; ban duplicate major versions where avoidable) |
| Node (build only) | Node LTS, `pnpm` |
| Web format / lint | `prettier` (with svelte plugin) · `eslint` (typescript + svelte) · `svelte-check` |
| Shell | `shellcheck` for `deploy/*.sh` |

Release profile (workspace `Cargo.toml`):

```toml
[profile.release]
opt-level = "s"     # agent and server are I/O-bound; size wins
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true
```

---

## 4. Dependencies

Only the crates below are approved. Adding one requires a line here, with its reason, in the same PR.

### 4.1 `priscus-report`

| Crate | Why |
| --- | --- |
| `serde` (derive) | Wire types |
| `ts-rs` (optional feature `ts`) | Generate TS types for the dashboard (server enables it in tests) |

### 4.2 `priscus-agent`

| Crate | Why |
| --- | --- |
| `serde`, `serde_json` | Report serialization; reading `package.json`, Docker API JSON |
| `toml` | Config file |
| `ureq` (rustls, no default features) | Blocking HTTPS client, including custom CA roots for `ca_file`. No async runtime in the agent. |
| `flate2` (miniz_oxide backend) | gzip the report; zlib for cargo-auditable data (P3) |
| `rustix` (fs) | `openat2(RESOLVE_IN_ROOT)` for `Root` |
| `object` (read, elf only) — P3 | Find `.go.buildinfo` / `.dep-v0` sections |
| `anyhow` | Error context in a binary |

CLI parsing is hand-written (three subcommands and one flag). Logging is a 20-line macro.

### 4.3 `priscus-server`

| Crate | Why |
| --- | --- |
| `tokio` (rt-multi-thread, macros, net, time, sync, signal) | Runtime |
| `axum` | HTTP routing and extractors |
| `axum-server` (tls-rustls) | Optional built-in TLS |
| `tower-http` (compression-gzip only) | Compress API JSON |
| `serde`, `serde_json`, `toml` | API, report, config |
| `rusqlite` (bundled) | SQLite |
| `reqwest` (rustls-tls, gzip, no default features) | Upstream registry client |
| `lettre` (smtp-transport, tokio1-rustls-tls, builder) | SMTP |
| `askama` | Compile-time email templates |
| `argon2` | Password hashing |
| `sha2`, `getrandom`, `base64` | Token generation and hashing |
| `jiff` | Time zones (system tzdb) for digests; RFC 3339 formatting |
| `semver` | npm, Go, Cargo version parsing |
| `flate2`, `lzma-rs`, `tar` | Report decompression; Debian `Packages.{gz,xz}`; `APKINDEX.tar.gz` |
| `tracing`, `tracing-subscriber` (fmt, json, env-filter) | Structured logs |
| `clap` (derive) | Server CLI with several subcommands |
| `anyhow` | Internal error context |
| build: `brotli`, `flate2` | Precompress embedded web assets |
| dev: `tower` (util) | `oneshot` requests in integration tests |

No ORM, no connection-pool crate (the pool is a `Vec<Mutex<Connection>>`), no `async-trait` (boxed futures), no rate-limit crate, no `chrono`.

### 4.4 `web`

Runtime: `svelte` only. Dev/build: `@sveltejs/kit`, `@sveltejs/adapter-static`, `vite`, `typescript`, `svelte-check`, `eslint`, `prettier`, `vitest`, `@playwright/test`. A virtual-list or chart library may be added only when a view needs it and hand-written code would be worse; record the reason here.

---

## 5. Coding patterns

These are the patterns to copy. The sketches show shape, not final code.

### 5.1 Errors

- Binaries use `anyhow::Result` with `.context("reading /var/lib/dpkg/status")` at the point of failure.
- Agent collectors **never** propagate errors upward. They turn them into the source's `error` string (or a collector-level error with a scope), and the run continues.
- Server handlers return `Result<Json<T>, ApiError>`. `ApiError` is a small hand-written enum (`BadRequest(String)`, `NotFound`, `Forbidden`, `Conflict(String)`, …) with `IntoResponse`. `From<anyhow::Error>` maps to `Internal` and logs the error chain with a request ID. Messages shown to users never include SQL or internal paths.

### 5.2 Database access

```rust
// db/mod.rs: the whole pool
pub struct Db { writer: Mutex<Connection>, readers: Vec<Mutex<Connection>>, next: AtomicUsize }

impl Db {
    pub async fn read<T: Send + 'static>(
        self: &Arc<Self>, f: impl FnOnce(&Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let db = self.clone();
        Ok(tokio::task::spawn_blocking(move || {
            let i = db.next.fetch_add(1, Relaxed) % db.readers.len();
            f(&db.readers[i].lock().unwrap())
        }).await??)
    }
    pub async fn write<T: Send + 'static>(/* same, on writer, inside a transaction */) -> anyhow::Result<T>;
}
```

- SQL lives next to the code that uses it, as string constants or inline literals with `?`/`:name` parameters. String formatting into SQL is forbidden. The single exception is the `Viewer` visibility fragment, which is a constant.
- Use `prepare_cached` for statements run in loops (ingest, recompute).
- Every write that spans more than one statement runs in one transaction.

### 5.3 Visibility

```rust
// auth/viewer.rs
pub struct Viewer { user_id: i64 }          // fields private: only auth and alerts construct it

impl Viewer {
    pub const VISIBLE: &'static str =
        "(SELECT id FROM hosts WHERE access = 'public' UNION SELECT host_id FROM host_owners WHERE user_id = :viewer)";
    pub fn owns(&self, conn: &Connection, host_id: i64) -> rusqlite::Result<bool>;
}

// api/hosts.rs
fn host_detail(conn: &Connection, viewer: &Viewer, id: i64) -> rusqlite::Result<Option<HostDetail>> {
    conn.query_row(
        &format!("SELECT … FROM hosts h WHERE h.id = :id AND h.id IN {}", Viewer::VISIBLE),
        named_params! { ":id": id, ":viewer": viewer.user_id() }, row_to_detail,
    ).optional()
}
```

`None` becomes `ApiError::NotFound`, whether the host is missing or hidden.

### 5.4 Ecosystems

One file per ecosystem holds everything about it: name normalization, version parsing and ordering, classification, and the upstream fetch. Pure functions (`compare`, `classify`, `normalize`) have table-driven tests in the same file, reading `testdata/versions/<eco>.csv` (`a,b,expected_ordering` and `installed,latest,expected_class`).

### 5.5 Logging

- Server: `tracing` with fields, not interpolated strings, e.g. `info!(host = %name, sources = n, ms = elapsed, "report ingested")`. Levels: `error` (needs a human), `warn` (degraded item: registry failure, broken source), `info` (one line per report, cycle and email batch), `debug` (everything else).
- Never log tokens, passwords, cookie values or email bodies.

### 5.6 Time

All stored times are `i64` Unix seconds UTC. Conversion to RFC 3339 happens only in API serialization. Time zones appear only in digest scheduling and email rendering (via `jiff`). Tests inject "now" as a parameter; no hidden clock reads inside pure logic.

### 5.7 Configuration

`config.rs` holds one `struct Config` with `serde` defaults that match the architecture. Durations are strings like `"30m"` or `"12h"`, parsed by one small function. Unknown keys are rejected. `priscus-server check-config` and `priscus-agent check` print the effective configuration, with secrets masked.

---

## 6. Testing strategy

Tests stay as plain as the code. No mocking frameworks: the seams are real files, an in-memory SQLite database and a local HTTP server.

### 6.1 Unit tests (inline `#[cfg(test)]`)

- **Version comparison**, every ecosystem (acceptance check 1). Vectors in `testdata/versions/`, collected from:
  - `deb`: dpkg's own `t/` comparison cases, epochs, `~`, `+deb13u1` revisions.
  - `pep440`: the `packaging` test suite cases (pre, post, dev, local, epochs), plus specifier matching for `Requires-Python`.
  - `semver`: the SemVer 2.0 precedence examples, npm loose strings (→ `unknown`), Go pseudo-versions.
  - `apk`: apk-tools' version test file.
- **Drift classification** per ecosystem, and the row-level computation in `drift.rs` (pre-release handling, `latest_tag`, `requires_python`, `latest_in_major`, `releases_behind`, `behind_since`).
- **Rule matching**: scope applicability (including author no longer an owner), precedence, ignore classes, pin ranges, snooze by date and by newer version (acceptance check 5).
- **Alert matching**: host modes, filters, min class, stale, baseline, mute, dedupe keys (acceptance check 6).
- Report validation limits.

### 6.2 Collector tests (agent `tests/`, against real sample files)

Each collector runs against fixture trees in `testdata/`, used as a `Root`, and its output is compared with expected JSON committed next to the fixture. Fixtures are real captures from real systems, trimmed but not hand-written. Required cases:

- dpkg: Debian 12, Debian 13, Ubuntu 24.04 status files, half-installed and deinstalled entries, multi-arch.
- apt: a trimmed real lists tree (release pocket, updates, security, NotAutomatic backports, a pins file) with upgradable, pinned, backports-only-newer and local-only packages, checked against `apt-cache policy`; one-line and deb822 sources. An ignored test compares every installed package of the machine running it with `apt-cache policy`.
- apk: Alpine 3.20 and 3.21 installed databases.
- python: venv with dist-info, legacy egg-info, `INSTALLER=debian` skipped, two Python minors.
- node: npm flat tree, nested duplicate versions, scoped packages, pnpm layout, symlinked workspace package.
- root: absolute symlinks resolve inside the fixture root; `..` escapes are refused.
- gobin / rustbin (P3): tiny committed binaries (< 2 MB each, built from a pinned example).

### 6.3 Server integration tests (`crates/server/tests/`)

These build `app(state)` over an in-memory database and drive it with `tower::ServiceExt::oneshot`. Upstream registries are an `axum` server on `127.0.0.1:0` serving `testdata/registry/` responses, so the real `reqwest` path runs.

Core scenarios: enroll → report → resolve → drift visible. A second report records upgrades, removals and source removal. A broken source keeps its packages. A collector-level error doesn't delete container sources. An out-of-order report gets 409. A revoked token gets 401. A registry 500 marks one package unknown while the rest resolve (acceptance check 7).

### 6.4 Visibility test (acceptance check 4)

One test builds users A, B and C, with hosts owned by A, co-owned by A and B, public, and owned by C. It then walks a **route table** that lists every `GET` and mutating route with a parameter builder. For each user it asserts:

- never an ID, name or package of an invisible host in any response;
- 404 for invisible host IDs;
- 403 for owner-only actions by non-owners on visible public hosts.

`api::mod.rs` exposes the list of registered routes, and the test **fails if a route is missing from the table**. New endpoints can't skip the check. Alert emails are covered by rendering every queued outbox message in the scenario and asserting the same.

### 6.5 Web tests

- `vitest` for formatting and filter logic.
- `playwright` smoke tests against a server started with a seeded database (`scripts/bench/seed`): login, overview totals, host view filters, package view, rule creation, alert rule preview.

### 6.6 Footprint and performance (CI, acceptance check 8)

- **Agent**: a CI job runs the agent in a Debian 13 container holding about 1,500 dpkg packages, a Python app and a Node app (about 1,200 node modules), and one nested container via Podman. The run uses `/usr/bin/time -v priscus-agent run --print`, and the job fails if max RSS exceeds 50 MB (whole run) or 30 MB (agent process alone), or if wall time exceeds 30 s.
- **Server**: `scripts/bench` generates a 50-host / 20,000-entry database, starts the server, replays one report per host, then hits each dashboard endpoint 200 times. The job fails if p95 exceeds 100 ms or peak RSS exceeds 120 MB.
- **Binary sizes**: the job fails if the agent is over 5 MB or the server over 20 MB.

### 6.7 Real-host acceptance scripts (`scripts/acceptance/`)

These run by hand at each gate on real machines. Each prints a diff and exits non-zero on mismatch.

- `compare-apt.sh`: `apt list --upgradable` vs `GET /hosts/{id}/packages` (system source, drift ≠ current).
- `compare-pip.sh <venv>`: `<venv>/bin/pip list --outdated --format=json` vs the app source.
- `compare-npm.sh <app>`: `npm outdated --json` vs the app source (direct only).
- `compare-container.sh <name>`: the container's own `dpkg-query -W`/`apk info -v`, `pip list` and `npm ls --all` vs the container sources (acceptance check 3).
- `restore-check.sh`: snapshot the API state, back up, wipe, restore, diff (acceptance check 9).

---

## 7. CI and release

### 7.1 Pull request pipeline (GitHub Actions)

1. `fmt`: `cargo fmt --check`, `prettier --check`.
2. `lint`: `cargo clippy --all-targets -- -D warnings`, `eslint`, `svelte-check`, `shellcheck`.
3. `test`: `cargo test --workspace` (includes the visibility test and the TS types drift check), `vitest`.
4. `web-build`: `pnpm build`; the server build embeds the output.
5. `deny`: `cargo deny check`.
6. `footprint` (on PRs touching `crates/` or `web/`): §6.6.
7. `e2e` (on main and nightly): playwright.

### 7.2 Release (tag `vX.Y.Z`)

- `.github/workflows/release.yml` starts on a pushed `v*` tag, or by hand (Actions → Release → Run workflow) with a version such as `1.0.0-rc.1`, in which case it creates the tag on the chosen branch's head. A version with a hyphen is published as a pre-release, which is how test builds are made.
- It first runs the whole CI workflow on that commit, stamps the version into `Cargo.toml` (the repository keeps a placeholder), then runs `scripts/release.sh`: the web app, then musl binaries for both architectures with `cargo zigbuild --release`.
- Artifacts, attached to a GitHub release with generated notes:
  - `priscus-server-X.Y.Z-<arch>.tar.gz` (server binary, both agent binaries with their `SHA256SUMS`, install scripts, systemd units, example config, `LICENSE`)
  - `priscus-agent-<arch>`, the agent binaries on their own
  - `SHA256SUMS` for all of the above
- Not built yet: `priscus-agent_X.Y.Z_<arch>.deb` (via `cargo-deb`, from the same binary) and an OCI image for the server.
- Versioning: SemVer for the product. The report `format` is independent and appears in the release notes.
- `CHANGELOG.md` lists one line per merged PR, grouped by requirement area.

### 7.3 Git workflow

Trunk-based. Short-lived branches, small PRs, one-line commit subjects (detail in the body only when needed). At least one review. Every PR must be green on §7.1 steps 1–5 before merge.

---

## 8. Delivery phases

Four phases and three gates. Each phase lists its goal, the requirements it delivers, its ordered work packages (WPs), and the gate that must pass before the next phase starts. WPs marked ∥ can run in parallel with the WP before them.

```mermaid
flowchart LR
  P1["Phase 1<br/>Core pipeline"] --> G1{{"Gate 1"}} --> P2["Phase 2<br/>First daily release<br/>(all Musts) · v1.0"] --> G2{{"Gate 2"}} --> P3["Phase 3<br/>Shoulds · v1.x"] --> G3{{"Gate 3"}} --> P4["Phase 4<br/>Coulds"]
```

A few cheap items are **pulled forward** out of priority order where doing them later would mean rework. Each is marked with ↑ and a reason.

### Phase 1: Core pipeline

**Goal:** an agent on a real Debian host with one Python app and one Node app shows correct drift in the dashboard, visible only to the host's owners.

**Delivers:** A1, A2 (listed paths), A3, A4, A5, A6, A9 ↑ (30 lines; avoids reshaping `send.rs`); ecosystems `deb`, `pypi`, `npm`; L1, L2, L3, L4, L5 (deb, PEP 440, SemVer); D1, D2, D3; U1, U2, U3, U5; P1, P2, P3; enrollment via CLI and API.

| WP | Work | Done when |
| --- | --- | --- |
| 1.1 | **Skeleton.** Workspace, three crates, `web/` scaffold, toolchain pin, lints, formatters, `deny.toml`, CI steps 1–5, release profile, component READMEs (stubs). | CI is green on an empty app; `cargo build --release` produces both binaries. |
| 1.2 | **Report crate.** v1 types exactly as architecture §6.2, `FORMAT = 1`, example reports in `testdata/reports/`. | Round-trip tests pass for all examples. |
| 1.3 ∥ | **Version rules.** `deb.rs`, `pep440.rs` (versions + specifiers), SemVer handling in `npm.rs`; `classify` for each; vectors in `testdata/versions/`. | Acceptance check 1 passes for deb, pypi and npm. |
| 1.4 ∥ | **Agent core.** Config, CLI, `log!`, `Root` with `openat2` and fallback, report assembly, gzip, `send.rs` with retries/backoff/`Retry-After`, exit codes. | `run --print` emits a valid empty report; send retries are proven against a local test server. |
| 1.5 | **System collector (host).** dpkg status parser, in-process apt candidates from the lists, os-release. | Collector tests against dpkg and apt fixtures pass; candidates on a real host match `apt-cache policy` and `apt list --upgradable`. |
| 1.6 ∥ | **App collectors.** `python.rs`, `node.rs` (with `direct`), discovery from `apps.paths`. | Fixture tests pass, including INSTALLER skip, nested and scoped node modules, and pnpm. |
| 1.7 ∥ | **Server core.** Config, `Db` (writer + readers, pragmas), migration runner with pre-migration backup, `0001_init.sql` (full schema from architecture §9), CLI `serve`, `migrate`, `backup`, `user add`, `host add` (prints the token). Auth: argon2id passwords, sessions, login and logout endpoints with rate limit, `Viewer`, host tokens. | Integration test: create a user, log in, `GET /me`. |
| 1.8 | **Ingest.** `POST /reports` with limits, validation, the snapshot diff, `changes` rows, broken-source and collector-error rules, 409 ordering. | §6.3 ingest scenarios pass. A 5,000-entry report ingests in ≤ 300 ms in a release build. |
| 1.9 | **Resolution and drift.** `Ecosystem` trait and registry; PyPI and npm fetchers with ETag, limits and backoff; deb candidate path; `resolve.rs` loop with `Notify`; `drift.rs` recompute (rule slot present but unused); `server_state` job status. | A registry fixture server proves L1 (one fetch per package across hosts), L2, L3 and L4. A registry 500 degrades one package only. |
| 1.10 | **Read API.** `GET /overview`, `/hosts`, `/hosts/{id}`, `/hosts/{id}/packages`, `/packages`, `/packages/{eco}/{name}`, `/environments`, `/ecosystems`, `/status`, `/healthz`; `POST /hosts`, `PUT /hosts/{id}/owners`, `PATCH /hosts/{id}`. TS type export and drift check. | The visibility test (§6.4) passes over every route present. |
| 1.11 | **Dashboard v0.** Login, overview (totals, worst hosts, stale hosts), host list, host view (sources → packages, client-side filter and sort), package view. Light and dark theme. | Playwright smoke passes against a seeded DB. Initial JS ≤ 120 KB gzipped. |
| 1.12 | **Packaging.** musl cross builds, systemd units (agent with hardening and capabilities, server), `install-agent.sh` served by the server with agent downloads and checksums, `install-server.sh`. | A fresh Debian 13 VM and a fresh Ubuntu 24.04 VM are each enrolled with one command. |
| 1.13 | **Measurement.** Agent footprint job, server bench job, `compare-apt/pip/npm.sh`. | The jobs run in CI. |

**Gate 1**

- [ ] Acceptance check 1 passes for `deb`, `pypi`, `npm`.
- [ ] Acceptance check 2 passes on one real Debian 13 host and one Ubuntu 24.04 host, each with a Python venv app and a Node app.
- [ ] Acceptance check 4 passes over every Phase 1 route.
- [ ] Acceptance check 7 passes: broken source, failing registry and silent host are each isolated.
- [ ] Acceptance check 8 passes: the agent footprint is within budget on the CI fixture host and on the real hosts.
- [ ] The server runs a week on a 1 vCPU / 1 GB VM with ≥ 5 hosts, idle RSS ≤ 40 MB, no error logs other than registry noise.

### Phase 2: First daily release (completes every Must) → v1.0.0

**Goal:** containers, rules, alerts and full account management. This is the first release worth using daily.

**Delivers:** A10, A8 ↑ (container resolution needs the reported repos), systemd app discovery (decided in architecture §2); ecosystem `apk` (Must); repo-index resolution for containers; R1, R2, R3, R4 ↑ (fields cost nothing when the table is first built); U4; U8 ↑ (otherwise enrollment needs shell access to the server; the API already exists); N1, N2, N3, N4, N5; P4; personal API tokens; user administration; retention; backup and restore; report format compatibility.

| WP | Work | Done when |
| --- | --- | --- |
| 2.1 | **Repos and channels.** Agent reports `channel.repos` (deb one-line and deb822, apk repositories) and `lists_updated_at`. Server stores the channel and shows "apt lists are N days old". | Fixture tests pass. |
| 2.2 ∥ | **apk.** `apk.rs` version rules and classification (vectors from apk-tools), agent apk collector. | Acceptance check 1 passes for apk. |
| 2.3 | **Containers (agent).** `runtime.rs` Unix-socket client, socket discovery (Docker, rootful and rootless Podman), container listing, `Root` per container, OS collector + app discovery from the main process, in-container dpkg candidates from lists, privilege detection, `check` output, collector-level errors. | Integration job: Docker and Podman containers (Debian-based Python app, Alpine Node app, distroless) are reported correctly; without privileges, the run succeeds with a containers error. |
| 2.4 ∥ | **Repo-index resolution (server).** `RepoIndex` upstream for deb (`Release` → `Packages.{gz,xz}`) and apk (`APKINDEX.tar.gz`), streamed, shared, cached; drift for candidate-less sources. | Recorded index fixtures resolve container packages; one index fetch serves many containers. |
| 2.5 ∥ | **systemd discovery.** `systemctl show` parsing, MainPID cwd and exe, batched `dpkg-query -S` exclusion. | A service-run app not listed in config is found on a real host; system daemons are not. |
| 2.6 | **Rules.** `rules.rs` validation and matching, integration into `drift.rs`, `/rules` API, hourly `recompute(All)`, Rules view (list, filter, create, delete) plus a "rule" action in host and package views. | Acceptance check 5 scenarios pass (unit + integration). |
| 2.7 ∥ | **Accounts.** Admin user management (create → invite link, disable, reset), invite and reset flows, personal API tokens (`/me/tokens`), token rotate and revoke (P4), owners and access editing, enrollment dialog with install command (U8), orphan-host reassignment, session-only enforcement on host admin endpoints. | Visibility test extended over the new routes; API-token refusal on session-only routes tested. |
| 2.8 | **Alerts.** Alert rule API and "My alerts" view (create, edit, delete), matching after recompute and stale-check, baselines, immediate coalescing, daily and weekly scheduling in the user's time zone, outbox + SMTP `Channel` with retries, askama templates (single + digest, by host), starter rule on user creation. | Acceptance check 6 scenarios pass with a local SMTP sink (a small test listener on `127.0.0.1`). Visibility asserted on rendered mail. |
| 2.9 ∥ | **Filters.** U4 across overview, hosts and packages: environment, access relation, ecosystem, drift class, name search; all in the URL. | Playwright filter tests pass. |
| 2.10 | **Operations.** Housekeeping job (retention, cleanup, `PRAGMA optimize`), `backup` command, `restore-check.sh`, upgrade procedure with pre-migration backup, `docs/operations.md` (`report::upgrade` waits for report format 2). Freeze `0001_init.sql`: from v1.0.0 on, schema changes are new migrations only. | Acceptance check 9 passes. An upgrade from the Gate 1 build to the v1.0 candidate keeps all data. |
| 2.11 | **Hardening.** Review limits, login throttling, CSP and headers, cookie flags behind a proxy, systemd hardening of both units, `cargo deny`, a pass over the security model (architecture §12). | Checklist signed off in the PR. |

**Gate 2 → tag v1.0.0**

- [ ] Acceptance checks **1–9** all pass (1 for deb, apk, pypi, npm; 2 on two real hosts; 3 on Docker and Podman hosts).
- [ ] Every Must requirement is ticked in the traceability matrix (§9) with a test reference.
- [ ] Footprint and bench jobs pass at the 50-host / 20,000-entry scale.
- [ ] `docs/operations.md` installs, upgrades, backs up and restores a server from scratch when followed literally by someone who didn't write it.

### Phase 3: Shoulds → v1.x minor releases

**Goal:** Go and Rust binaries, auto-discovery, richer drift detail, history views, rule and alert comfort.

**Delivers:** A7; ecosystems `go`, `cargo`; L6, L7, L8; D4, D5; U6, U7; N6, N7, N8.

| WP | Work | Done when |
| --- | --- | --- |
| 3.1 | **Go and Rust.** Agent `gobin.rs` (buildinfo parsing incl. replacements) and `rustbin.rs` (cargo-auditable); server `go.rs` (proxy, case-encoding, pseudo-versions, `@latest`, retracted versions excluded) and `cargo.rs` (sparse index + 1 rps API). | Acceptance check 1 passes for go and cargo. A Go service and a Rust service on a real host match `go version -m` and `cargo audit bin` output. |
| 3.2 ∥ | **Auto-discovery (A7).** Process scan (`/proc/*/exe`, cwd) for non-system executables; `apps.roots` scanning; de-duplication with config and systemd candidates. | A real host with an unlisted app shows it; agent footprint still within budget. |
| 3.3 ∥ | **Drift detail.** UI shows `latest_in_major` (L6), release dates and "behind for N days" (L7, D4), unknown with last-known answer and its age (L8). | UI and API tests pass. |
| 3.4 ∥ | **Reboot flag (D5).** Agent kernel and reboot detection; host badge; filter "needs reboot". | Fixture tests and real-host check pass. |
| 3.5 | **History (U6).** Changes view (timeline with host, package and kind filters, cursor pagination), host history and package history tabs. | Playwright tests pass. A query over a year of synthetic changes takes ≤ 100 ms. |
| 3.6 ∥ | **Inline rules (U7).** Create, edit and remove rules next to the package row, with scope picker and reason. | Playwright tests pass. |
| 3.7 ∥ | **Alert comfort.** Mute until (N6), preview while editing (N7), layout by package (N8) templates. | Unit + mail-sink tests pass. |

**Gate 3**

- [ ] Acceptance checks 1–9 re-run green with Go and Cargo included.
- [ ] Every Should requirement is ticked in §9 with a test reference.
- [ ] Footprint and bench budgets still hold, with A7 enabled on the fixture host.

### Phase 4: Coulds

There is no gate after this phase: each item ships on its own, in a minor release, once it has its tests and docs.

| Item | Req | Notes |
| --- | --- | --- |
| Extra system sources: Flatpak, Snap | A11 | Linux collectors; the server needs no upstream for Flatpak/Snap beyond what the host reports (remote metadata), so design the candidate path at the time. |
| Homebrew, winget | A11 | Needs macOS and Windows agent builds: `Root` and the systemd parts become platform-gated. Plan as its own mini-design. |
| Composer, RubyGems | ecosystems | One agent collector + one server ecosystem each. |
| dnf/rpm, pacman | ecosystems | System collectors + host candidate (`dnf check-update`, `pacman -Qu`) + rpm/pacman version rules. |
| Deprecated / yanked / abandoned flags | L9 | Data is already in `upstream.releases` and `deprecated`; adds `abandoned_after` config and UI badges. |
| CSV / JSON export | U9 | `GET /export`, streaming CSV writer. |
| More alert channels | N9 | Webhook first (`Channel` impl + per-rule channel field). |
| SSO | P5 | OIDC authorization-code flow; users are matched by email; local login stays available. |
| Container image tag tracking | (spec open question) | Revisit after v1; the report already carries `container.image`. |

---

## 9. Traceability matrix

Phase = where it is delivered (↑ = pulled forward). Test = where it is proven. Every row must have a passing test reference before its gate.

| ID | Pri | Phase | Main modules | Proven by |
| --- | --- | --- | --- | --- |
| A1 | Must | 1 | agent `system/dpkg.rs`, `system/apt.rs` | collector fixtures; `compare-apt.sh` |
| A2 | Must | 1 (paths), 2 (systemd) | agent `apps/*` | collector fixtures; `compare-pip.sh`, `compare-npm.sh` |
| A3 | Must | 1 | agent `send.rs`; server `api/reports.rs`, `ingest.rs` | ingest integration tests |
| A4 | Must | 1 | `deploy/systemd/priscus-agent.timer`, agent CLI | install test on fresh VMs |
| A5 | Must | 1 | agent (no write paths), systemd `ReadOnlyPaths` | footprint job runs the agent on a read-only root filesystem and asserts success |
| A6 | Must | 1 | agent `config.rs` | config tests (unknown key rejected) |
| A7 | Should | 3 | agent `apps/discover.rs` | real-host check; fixture `/proc` tree |
| A8 | Should | 2 ↑ | agent `system/apt.rs`, `apk.rs` | fixture tests |
| A9 | Should | 1 ↑ | agent `send.rs` | retry test against a local server |
| A10 | Must | 2 | agent `containers/*` | container integration job; `compare-container.sh` |
| A11 | Could | 4 | new collectors | per-collector fixtures |
| L1 | Must | 1 | server `resolve.rs` | "one fetch per package" integration test |
| L2 | Must | 1 | `drift.rs`, each ecosystem | drift unit tests (pre-release cases) |
| L3 | Must | 1 | `resolve.rs` | cache TTL + rate limit tests |
| L4 | Must | 1 | `drift.rs` (deb candidate) | ingest → drift test with candidates |
| L5 | Must | 1 (deb, pypi, npm), 2 (apk), 3 (go, cargo) | `ecosystem/*` | `testdata/versions` vectors (acceptance check 1) |
| L6 | Should | 3 | `drift.rs`, UI | drift unit tests; UI test |
| L7 | Should | 3 | `resolve.rs`, UI | fetcher fixture tests |
| L8 | Should | 3 | `resolve.rs`, `drift.rs`, UI | registry-failure integration test |
| L9 | Could | 4 | `drift.rs`, UI | unit tests |
| D1 | Must | 1 | `ecosystem/*::classify`, `drift.rs` | classification vectors |
| D2 | Must | 1 | `drift.rs` | unit tests |
| D3 | Must | 1 | `api/hosts.rs`, `api/packages.rs` (rollup SQL) | integration tests; bench |
| D4 | Should | 3 | `drift.rs`, UI | unit tests |
| D5 | Should | 3 | agent `host.rs`, UI | fixture tests |
| R1 | Must | 2 | `rules.rs`, `drift.rs` | rule unit + integration tests (acceptance check 5) |
| R2 | Must | 2 | `rules.rs`, `drift.rs` | same |
| R3 | Must | 2 | `rules.rs`, `jobs.rs` (hourly recompute) | same, with injected clock |
| R4 | Should | 2 ↑ | `rules` table, API, UI | API test |
| U1 | Must | 1 | `api/hosts.rs` overview, web `/` | integration + playwright |
| U2 | Must | 1 | `api/hosts.rs`, web `/hosts/[id]` | same |
| U3 | Must | 1 | `api/packages.rs`, web `/packages/…` | same |
| U4 | Must | 2 | API filters, web filters | playwright filter tests |
| U5 | Must | 1 | API `stale` field, overview | integration test with injected clock |
| U6 | Should | 3 | `api/changes.rs`, web `/changes` | integration + playwright |
| U7 | Should | 3 | web host and package views | playwright |
| U8 | Should | 2 ↑ | `api/hosts.rs`, `install-agent.sh`, web `/settings/hosts` | playwright + fresh-VM install |
| U9 | Could | 4 | `api/export.rs` | integration test |
| N1 | Must | 2 | `api/alert_rules.rs`, web `/alerts` | API tests |
| N2 | Must | 2 | `alerts.rs` scheduling | unit tests with injected clock and time zones |
| N3 | Must | 2 | `mail.rs` SMTP | mail-sink integration test |
| N4 | Must | 2 | `alert_items` key, `alerts.rs` | dedupe scenarios (acceptance check 6) |
| N5 | Must | 2 | `alerts.rs` send-time re-check | visibility test on outbox |
| N6 | Should | 3 | `alerts.rs` | unit tests |
| N7 | Should | 3 | `/alert-rules/preview`, web | API + playwright |
| N8 | Should | 3 | email templates | template tests |
| N9 | Could | 4 | `mail.rs` `Channel` | integration test |
| P1 | Must | 1 | `auth/*`, `Viewer` | visibility test (acceptance check 4) |
| P2 | Must | 1 | `api/hosts.rs` owners and access | API tests (≥ 1 owner invariant) |
| P3 | Must | 1 | `auth/token.rs` | host token on any other route → 401 |
| P4 | Must | 2 | `api/hosts.rs` token routes, web | API + playwright |
| P5 | Could | 4 | `auth/oidc.rs` | integration test with a stub IdP |
| NFR footprint | — | 1, re-checked at every gate | all | §6.6 jobs (acceptance check 8) |
| NFR backup/restore | — | 2 | `main.rs backup`, docs | `restore-check.sh` (acceptance check 9) |
| NFR upgrades | — | 2 | migrations (and `report::upgrade` once format 2 exists) | upgrade test |

---

## 10. Definition of done (every PR)

- [ ] It follows the [Coding Guidelines](coding-guidelines.md) review checklist.
- [ ] It implements what the architecture says, or updates the architecture in the same PR.
- [ ] It has tests at the right level (§6), named with requirement IDs where they prove one.
- [ ] `fmt`, `lint`, `test`, `deny` are green; footprint jobs too when relevant.
- [ ] It adds no dependency outside §4 without adding it there with a reason.
- [ ] It adds no host-data query without `&Viewer`, and no route missing from the visibility test table.
- [ ] Logs carry no secrets; user-facing errors carry no internals.
- [ ] The component README or `docs/operations.md` is updated if behavior, config or install changed.
- [ ] The commit subject is one line and describes the change.

---

## 11. Risks and mitigations

| Risk | Impact | Mitigation |
| --- | --- | --- |
| Candidate computation drifts from apt's policy (new pin syntax, new release flags) | Wrong candidates, so wrong drift on hosts | Parity check: an ignored test compares every installed package with `apt-cache policy`, run with `cargo test -p priscus-agent -- --ignored` on a Debian and an Ubuntu host with uncompressed lists before each release. Unsupported pins are logged and ignored, never guessed. `compare-apt.sh` checks the whole chain against `apt list --upgradable`. |
| Container images have no apt lists or apk cache | No candidate | Repo-index resolution on the server (WP 2.4). |
| `openat2` is missing on old kernels (< 5.6) | Container paths resolve wrongly | Component-wise fallback resolver in `Root`, with tests. |
| npm packuments are huge (tens of MB for a few packages) | Memory spikes during resolution | Partial deserialization with `IgnoredAny`, 32 MB body cap, concurrency 4. The bench job watches peak RSS. |
| `pip list --outdated` parity depends on `Requires-Python` | Acceptance check 2 mismatches | Python version reported as channel; specifier filtering in `drift.rs`; covered by tests. |
| The `docker` group is root-equivalent | Security concern with containers enabled | `--minimal` install, documented trade-off; capabilities rather than full root; read-only unit. |
| SQLite writer contention as hosts grow | Slow ingest | Single writer with short transactions; ingest ≤ 300 ms at 5,000 entries gives about 100× headroom over 50 hosts every 6 h. |
| Visibility regressions in new endpoints | Data leak between users | Route-table visibility test that fails when a route is unlisted; `Viewer` required by function signatures. |
| Registry policy changes (rate limits, User-Agent rules) | Blocked lookups | Per-registry limits in config; `resolver.contact`; ETags reduce load. |
