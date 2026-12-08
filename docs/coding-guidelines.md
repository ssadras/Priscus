# Priscus — Coding Guidelines

Status: binding for every contributor, human or AI · Dec 2026
Related: [Project Specification § Code standards](../Project%20Specification.md#code-standards), [Architecture](architecture.md), [Implementation Plan](implementation.md).

Priscus code should read as if an experienced developer wrote it by hand, for the people who will maintain it. This document turns that into concrete rules. It covers how code is *written*. Which crates, tools and patterns are approved lives in the implementation plan (§3–§5); this document doesn't repeat them.

When a rule here conflicts with a reviewer's taste, the rule wins. When a rule gets in the way of clear code, raise it and change the document. Don't quietly break it.

---

## 1. The four qualities

Every change is reviewed against these four.

| Quality | Means | Does not mean |
| --- | --- | --- |
| **Human-like** | Reads naturally. Named the way a colleague would name it. Structured the way you would explain it out loud. | Generated boilerplate, uniform scaffolding, comments narrating each line. |
| **Concise** | Nothing that doesn't earn its place. The shortest *clear* version wins. | Clever one-liners, cryptic abbreviations, packing logic to save lines. |
| **Exact** | Says precisely what is true: precise types, precise names, precise errors, no "maybe" states. | Stringly-typed data, `Option` everywhere "just in case", vague names like `data` or `info`. |
| **Extendable** | The next ecosystem, channel or field drops in where the architecture says it will, without touching unrelated code. | Speculative interfaces, config flags, plugin systems or "generic" layers for futures nobody asked for. |

Extendable and concise pull against each other. The way through: **extend through the seams the architecture names** (the `Ecosystem` trait, the agent collector traits, `Channel`), and keep everything else concrete. Concrete code is easy to generalize later. Premature generality is hard to remove.

---

## 2. Writing code that needs to exist

- **No code without a reason.** If nothing calls it, delete it. If one place calls it and inlining reads just as well, inline it.
- **Extract a function when it gets a name worth reading**, not because a block reached some length. `fn is_system_installer(name: &str) -> bool` earns its place. `fn process_step_2()` does not.
- **No forwarding wrappers.** A function that only calls another function with the same arguments is noise.
- **No getters or setters that do nothing.** Make the field `pub` (or `pub(crate)`) or keep it private. Accessors exist only to protect an invariant, like `Viewer::user_id()`.
- **No speculative parameters, options or generics.** Add a parameter when a second caller needs it, not before.
- **Delete, don't comment out.** Git remembers. No `// old version`, no `#[allow(dead_code)]` to keep something "for later".
- **Prefer the standard library**, then an approved crate, then your own code. A new dependency follows implementation plan §4.

```rust
// No: a wrapper, a vague name and a needless allocation
fn get_package_name(pkg: &Package) -> String { pkg.name.clone() }

// Yes: use the field
let name = &pkg.name;
```

---

## 3. Naming

Names are the main documentation. Spend time on them.

- **Say what it is or does, in plain words.** `installed_version`, `stale_after`, `fetch_releases`, `upgrade_report`.
- **Use the domain vocabulary** from the spec and architecture, consistently: *host, source, package, installed, latest, candidate, drift, gap, rule, alert rule, environment, owner, viewer*. Never introduce a synonym (*machine, node, dependency, target, subscription*) for an existing concept.
- **Banned without a specific meaning:** `Manager`, `Helper`, `Util(s)`, `Handler`, `Service`, `Processor`, `Data`, `Info`, `Item`, `Base`, `Common`, `Misc`. `api/hosts.rs` is a module of host endpoints, not a `HostHandler`.
- **No abbreviations** beyond universal ones (`id`, `url`, `db`, `http`, `tz`, `rps`) and the ecosystem IDs (`deb`, `apk`, `pypi`, `npm`, `go`, `cargo`). Write `package`, not `pkg`; `environment`, not `env` (except environment *variables*).
- **Booleans read as facts:** `reboot_required`, `is_prerelease`, `counted`. Never `flag`, `check` or `status` for a boolean.
- **Functions are verbs and values are nouns:** `classify(installed, latest) -> Drift`, not `drift_classifier(...)`.
- **Units in names** when the type doesn't carry them: `timeout_secs`, `max_body_bytes`, `released_at` (Unix seconds by convention, per architecture §7.2).
- **Rust:** standard casing (`snake_case`, `UpperCamelCase`, `SCREAMING_SNAKE_CASE`). **TypeScript/Svelte:** `camelCase` values, `PascalCase` components and types, `kebab-case` route folders. **SQL:** `snake_case`, plural table names, singular column names.

---

## 4. Comments and documentation

**Comments explain *why*, never *what*.** The code already says what.

Write a comment only when a reader would otherwise ask "why is it like this?":

- a non-obvious constraint (an external format quirk, a registry policy, a kernel behavior);
- a deliberate trade-off or a rejected alternative that looks better at first glance;
- a reference to a spec requirement or an external spec, when the link explains the rule.

```rust
// No: restates the code
// Loop over packages and insert each one
for package in &source.packages { insert(package)?; }

// No: banner
// ============ INGEST ============

// Yes: explains a constraint the code can't show
// Absolute symlinks in a container must resolve inside the container, not on the host;
// plain open() on /proc/<pid>/root would follow them to host paths.
let file = root.open(path)?;

// Yes: points to the rule that makes this correct
// pip list --outdated hides releases whose Requires-Python excludes the venv's interpreter.
releases.retain(|r| r.admits_python(python));
```

Rules:

- **No doc comments on self-explanatory items.** `/// Returns the host name` above `fn host_name()` is clutter. Write a doc comment (`///`) on public items whose contract isn't obvious from the signature: units, invariants, ordering, what `None` means.
- **No commented-out code, no `TODO` without an issue.** Write `// TODO(#42): …` or nothing.
- **No noise markers:** no author tags, dates, `// end of function` or ASCII art.
- **Keep comments true.** A stale comment is worse than none. Changing code means updating or deleting its comment.
- **No generated API essays.** Each component has one short README: what it does, how to run it, how to configure it.

---

## 5. Exactness

- **Make invalid states unrepresentable.** Use enums, not strings and not boolean pairs:
  ```rust
  // No
  struct Rule { kind: String, range: Option<String>, until: Option<i64>, classes: Option<Vec<String>> }

  // Yes
  enum RuleEffect { Ignore { classes: Option<Vec<Drift>> }, Pin { range: VersionRange }, Snooze { until: Option<i64>, until_latest: Option<String> } }
  ```
- **Parse at the boundary, trust inside.** Report JSON, config files, API bodies and registry responses are validated once, where they enter, into precise types. Inner code doesn't re-check them.
- **`Option` means "can really be absent".** If a value always exists after construction, it isn't optional. Never use `Option` to avoid deciding.
- **No magic values.** No `-1` for "unknown" and no `""` for "none". Use `Option` or an enum variant (`Drift::Unknown`).
- **Name constants that carry meaning** (`const MAX_REPORT_BYTES: usize = 64 << 20;`). Leave `0` and `1` and obvious literals inline.
- **Versions are never compared as strings.** Always go through the ecosystem's `compare` (spec L5).
- **Time is `i64` Unix seconds UTC** inside the server. Conversions happen only at the edges (architecture §7.2).
- **Exact errors.** An error message says what failed and on what: `"parsing /var/lib/dpkg/status line 812: missing Version"`, not `"parse error"`.

---

## 6. Functions and modules

- **One job per function and per file.** If you need "and" to describe it, split it, unless the parts are always read together.
- **Short is a result, not a target.** Most functions fit on a screen. A longer one is fine if it reads straight down, like the ingest diff. Splitting it into fragments that only make sense together is worse.
- **Linear flow first.** Prefer early returns and `?` over nested `if` and `match` pyramids. Keep the main path left-aligned.
  ```rust
  let Some(host) = host_by_token(conn, &token)? else { return Err(ApiError::Unauthorized) };
  ```
- **Pure core, effects at the edges.** Version comparison, classification, rule matching, drift computation and alert matching are pure functions over data. I/O (SQL, HTTP, files) happens around them. This keeps the logic testable without setup.
- **Pass what is needed, not the world.** `fn classify(installed: &str, latest: &str)` beats `fn classify(state: &AppState, row: &InstalledRow)`.
- **Arguments:** more than four usually means a missing struct. Boolean arguments that change behavior become enums or two functions.
- **Visibility:** private by default. `pub(crate)` before `pub`. A crate's public surface is deliberate.
- **Module layout follows the architecture module map.** A new module needs a reason the existing ones can't hold it.

---

## 7. Errors

The implementation plan §5.1 defines the error types. These rules govern their use:

- **Handle errors that can really happen, where something useful can be done.** Elsewhere, propagate them with `?` and add context.
- **Add context once, at the point of knowledge:** `.with_context(|| format!("reading {}", path.display()))`. Don't re-wrap the same error at every level.
- **No blanket catch-and-ignore.** `let _ = fallible();` and `.ok()` that drop errors need a comment saying why ignoring is correct.
- **No defensive checks for impossible states.** If the type system or an earlier validation guarantees it, don't check again. If it truly "can't happen" but would be a bug, `unreachable!`/`expect("why this holds")` is honest, but never on data from outside.
- **`unwrap()` is for tests and for invariants with an obvious reason.** In production code prefer `expect("…")` with the reason, e.g. a poisoned mutex or a static regex.
- **Degrade one item, not the whole** (architecture principle 6). In loops over sources, packages or registries, an error becomes that item's error state and the loop continues.

---

## 8. Extensibility, the right way

- **Extend only at the named seams:** `Ecosystem` (server), `SystemCollector` / `AppCollector` (agent), `Channel` (alerts). Adding an ecosystem or a channel must not need edits elsewhere beyond one registry line (architecture §15). If it does, fix the seam rather than patching around it.
- **Everywhere else, stay concrete.** No traits with one implementation, no factories, no builder for a struct with three fields, no dependency-injection containers, no config flag without a real second use.
- **Data over code for variations.** Per-registry limits are a table in config, not a subclass per registry.
- **Open for addition, closed for surprise.** New report fields are optional and additive (architecture §6.1). New API fields are additive. New migrations never edit old ones after v1.0.
- **The rule of two:** generalize when the second real case arrives, and do it in that PR, with both cases as the tests.

---

## 9. Rust specifics

- Edition 2024, `rustfmt` defaults, `clippy -D warnings`. Their output is not debated.
- Prefer iterators when they read clearly; use a plain `for` loop when the body has side effects or early exits. Readability decides, not fashion.
- Borrow by default (`&str`, `&[T]`, `&Path`); clone only when ownership is needed, never to silence the borrow checker without thinking.
- `impl Trait` in argument position for simple generics; named generics only when the type is referenced twice.
- No `unsafe` outside `crates/agent/src/root.rs` and only behind a `// SAFETY:` comment. Prefer `rustix` so even that isn't needed.
- No macros where a function works. A declarative macro needs a comment explaining why a function can't do it.
- Derive what's needed (`Debug`, `Clone`, `PartialEq`, `serde`) and no more. Don't derive `Default` on types with no meaningful default.
- Async only in the server. Never block in async code: SQLite goes through `Db::read`/`Db::write` (`spawn_blocking`).
- SQL is written inline as readable, formatted string literals with named parameters, next to the code that uses it. No SQL built by string concatenation except the constants `Viewer::VISIBLE` and `hosts::RELATION`.

## 10. TypeScript and Svelte specifics

- `strict` TypeScript. No `any`, no non-null `!` without a reason, no `@ts-ignore`. API types come from `types.gen.ts` and are never redeclared by hand.
- Svelte 5 runes. A component does one thing; a page composes components. Split a component when part of it is reused or it passes about 200 lines, not before.
- State lives in the URL (filters, selection) or in the component. Add a shared store only for truly global state (current user).
- No `{@html}` with server data.
- CSS: component-scoped styles plus global custom properties for theme tokens. No inline style strings except for computed geometry (chart widths).
- `prettier`, `eslint` and `svelte-check` decide formatting and style.

## 11. SQL and migrations

- Readable, formatted queries with keywords in UPPER CASE and one clause per line when it's longer than a line.
- Every query reading host data includes the `Viewer` fragment (architecture §9.1).
- Indexes are added with the query that needs them, in the same migration.
- Migration files are append-only after v1.0.0. Each one does one thing and has a one-line comment on *why* if that isn't obvious.

---

## 12. Tests

- **Tests are code too:** same naming, same conciseness, no clutter.
- **Table-driven** for pure logic: one row per case, read from `testdata/` when shared.
  ```rust
  #[test]
  fn l5_debian_ordering() {
      for (a, b, want) in vectors("deb/compare.csv") {
          assert_eq!(compare(&a, &b), Some(want), "{a} vs {b}");
      }
  }
  ```
- **Real inputs:** collectors are tested against real captured files (implementation plan §6.2), never hand-invented fixtures that "look right".
- **One behavior per test**, named as a sentence about that behavior, carrying a requirement ID when it proves one: `r3_snooze_returns_when_newer_version_appears`.
- **No mocking frameworks.** Use the seams that exist: files, in-memory SQLite, a local HTTP server, an injected `now`.
- **No sleeps or wall-clock dependence.** Time is a parameter.
- Assertions say what was expected. Prefer `assert_eq!` with a message over `assert!(x == y)`.

---

## 13. Commits and pull requests

- **Small, focused changes.** One concern per PR. Refactors go apart from behavior changes.
- **Branch names** are clean, readable and say what the work is: `<type>/<short-topic>` in lowercase kebab-case, where type is one of `feature`, `fix`, `docs`, `refactor`, `test` or `chore`. Add the requirement ID when there is one. Examples: `feature/r2-pin-rules`, `fix/apk-revision-ordering`, `docs/architecture-and-plan`. No tool or AI names, no personal names, no random or generated suffixes.
- **Commit subject:** one line, imperative, describes the change (`Add apk version ordering`). Body only when the *why* isn't obvious.
- **PR description:** what changed, why, requirement IDs, and for any new dependency, task or cache its footprint cost (implementation plan §1).
- **Review checks this document first:** naming, comments, exactness, seams. Then correctness.

---

## 14. Review checklist

Before requesting review, read your diff as a stranger would and check:

- [ ] Every new function, type, parameter and file is used and has a reason to exist.
- [ ] Names use the domain vocabulary; no banned names or abbreviations.
- [ ] Comments only explain *why*; no restating, banners or commented-out code.
- [ ] Types make invalid states unrepresentable; input is parsed at the boundary.
- [ ] Errors are handled where useful, with context added once; nothing silently ignored.
- [ ] Extension happened only through the named seams; no speculative abstraction.
- [ ] Host data is read only through `&Viewer`.
- [ ] Tests are plain, table-driven where it fits, on real inputs, with requirement IDs.
- [ ] Formatter and linter are clean.
- [ ] The branch name follows §13.
- [ ] Nothing here would surprise the next maintainer.
