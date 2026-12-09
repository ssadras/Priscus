# Contributing to Priscus

Thanks for helping. Bug reports, fixes, new ecosystems, docs and reviews are all welcome. This guide covers how to get set up, how work is organized, and what a pull request needs before it can merge.

By taking part you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Before you start

- **Found a bug?** Search the [issues](../../issues) first, then open one with the bug template. Include the agent or server version and, where it matters, the redacted report or log lines.
- **Found a security problem?** Do not open an issue. Follow [SECURITY.md](SECURITY.md).
- **Want a feature?** Open a feature request first, unless it is already in the roadmap below. Priscus is deliberately small (see [Architecture](docs/architecture.md) §1 and §16, "Deliberately not built"), so agreeing on the shape before you write code saves everyone time.
- **Looking for something to do?** Issues labelled `good first issue` and `help wanted` are ready to pick up. Comment on the issue so nobody else starts the same work.

## How the project is documented

Read these before a non-trivial change. They are binding for every contributor:

| Document | What it gives you |
| --- | --- |
| [Project Specification](Project%20Specification.md) | What Priscus does and why, with the requirement IDs (A1, L4, R2…) used everywhere else |
| [Architecture](docs/architecture.md) | Components, data model, wire format, security model, extension points |
| [Implementation Plan](docs/implementation.md) | Repository layout, dependencies, testing strategy, roadmap, definition of done |
| [Coding Guidelines](docs/coding-guidelines.md) | How code is written and reviewed |
| [Operations](docs/operations.md) | Installing and running a server |

If your change makes one of these wrong, update it in the same pull request.

## Development setup

You need:

- Linux (the agent reads `/proc`, dpkg and apk files; macOS works for the server and dashboard only)
- [rustup](https://rustup.rs). The toolchain (Rust 1.97.0 with rustfmt and clippy) is pinned in `rust-toolchain.toml` and installs itself on first use.
- Node.js 22 and pnpm 10
- `shellcheck`, and optionally [`cargo-deny`](https://github.com/EmbarkStudios/cargo-deny)

The server embeds the dashboard at build time, so build the web app first:

```bash
cd web && pnpm install && pnpm build && cd ..
```

```bash
cargo build --workspace
```

### Running it locally

Start a server with a throwaway configuration:

```bash
mkdir -p /tmp/priscus && cp deploy/server.example.toml /tmp/priscus/server.toml
```

Edit `/tmp/priscus/server.toml` so that `listen = "127.0.0.1:8080"`, `public_url = "http://127.0.0.1:8080"`, and `data_dir` and `agents_dir` point to `/tmp/priscus`. Then create a user (the password is read from standard input) and start it:

```bash
echo 'a long local password' | cargo run -p priscus-server -- --config /tmp/priscus/server.toml user add you@example.com --name You --admin
```

```bash
cargo run -p priscus-server -- --config /tmp/priscus/server.toml serve
```

To work on the dashboard with hot reload, run `pnpm dev` in `web/` and set the server's `public_url` to `http://localhost:5173` (see [web/README.md](web/README.md)).

To feed it real data, create a host and point an agent at it:

```bash
cargo run -p priscus-server -- --config /tmp/priscus/server.toml host add my-laptop --owner you@example.com > /tmp/priscus/token
```

Write an agent config based on `deploy/agent.example.toml` with `server = "http://127.0.0.1:8080"` and `token_file = "/tmp/priscus/token"`, then:

```bash
cargo run -p priscus-agent -- --config /tmp/priscus/agent.toml run
```

`run --print` prints the report instead of sending it, and `check` shows what the agent would scan and which privileges it is missing.

## Checks

Pull requests run the same checks as below. Run them before you push:

```bash
cargo fmt --all --check
```

```bash
cargo clippy --workspace --all-targets -- -D warnings
```

```bash
cargo test --workspace
```

```bash
cargo deny check
```

```bash
shellcheck deploy/*.sh scripts/*.sh scripts/bench/*.sh scripts/acceptance/*.sh
```

```bash
cd web && pnpm check && pnpm lint && pnpm test && pnpm build
```

Browser tests (Playwright, needs Chromium) for dashboard changes:

```bash
cd web && pnpm e2e
```

If you change an API type, regenerate the TypeScript types and commit the result:

```bash
UPDATE_API_TYPES=1 cargo test -p priscus-server --test types
```

CI also runs a footprint check on the agent and a latency and memory benchmark on the server (`scripts/bench/`). Priscus targets a 1 vCPU / 1 GB VM, so a change that blows those budgets will not merge even if every test passes.

## Making a change

1. **Branch** from `main`. Name it `<type>/<short-topic>` in lowercase kebab-case, where type is `feature`, `fix`, `docs`, `refactor`, `test` or `chore`, for example `fix/apk-revision-ordering` (see [Coding Guidelines](docs/coding-guidelines.md) §13).
2. **Keep it small.** One concern per pull request. Refactors go apart from behavior changes.
3. **Test at the right level** ([Implementation Plan](docs/implementation.md) §6). Collectors are tested against real sample files in `testdata/`; never invent the format of a file you parse. Version ordering is tested against the package manager's own behavior.
4. **Commit** with a one-line, imperative subject that says what changed (`Add apk version ordering`). Add a body only when the reason isn't obvious.
5. **Open the pull request** and fill in the template. Link the issue and name the requirement IDs it touches.

A maintainer reviews against the [Coding Guidelines](docs/coding-guidelines.md) checklist first, then for correctness. Expect questions; they are about the code, not about you.

### Rules that are easy to miss

- **Visibility.** Every query that touches host data goes through `&Viewer`, and every new route is added to the table in `crates/server/tests/visibility.rs`. A user must never learn that a host they can't see exists.
- **Schema.** `crates/server/migrations/0001_init.sql` is frozen. Schema changes go into a new numbered migration.
- **Report format.** The agent-to-server report format is a public contract ([Architecture](docs/architecture.md) §6). Adding an optional field is fine; removing or changing one needs a format bump and a discussion first.
- **Dependencies.** New crates and npm packages need a reason in the pull request, a licence that `cargo deny` accepts, and an entry in [Implementation Plan](docs/implementation.md) §4.
- **No new plug-in seams.** Extend Priscus through the seams listed in [Architecture](docs/architecture.md) §15 (ecosystems, app collectors, system collectors, alert channels). Adding an ecosystem is one agent collector and one server `Ecosystem` implementation, with tests against the real registry's data.

### Authorship

You are responsible for every line you submit, however you wrote it, and you get the credit for it. Commit under your own name. Don't add AI co-author trailers, tool signatures or generated-by footers to commits, pull requests or comments.

## Roadmap

The phases are in [Implementation Plan](docs/implementation.md) §8. Phase 3 (Go and Rust binaries, auto-discovery, drift detail, history views) and Phase 4 (more package managers, export, webhooks, SSO) are open for contributions. Comment on or open an issue for the item before starting, so the design can be agreed first.

## Licence

Priscus is released under the [GNU Affero General Public License v3.0](LICENSE) (AGPL-3.0-only). By contributing, you agree that your contributions are licensed under it too, and you keep the copyright of what you write.
