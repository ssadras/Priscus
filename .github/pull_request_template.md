## What and why

<!-- What changed and why. Link the issue (Fixes #123) and name the requirement IDs it touches. -->

## Footprint

<!-- For a new dependency, background task or cache: what it costs in binary size, memory or requests. Otherwise "none". -->

## Checklist

- [ ] Follows the [Coding Guidelines](https://github.com/ssadras/Priscus/blob/main/docs/coding-guidelines.md) review checklist
- [ ] Tests at the right level, on real inputs
- [ ] `cargo fmt`, `clippy`, `cargo test`, `cargo deny` and the web checks pass locally
- [ ] Host data is read only through `&Viewer`; new routes are in the visibility test
- [ ] Docs updated where behaviour, config, the API or install changed
- [ ] No schema change to `0001_init.sql`; new migrations only
