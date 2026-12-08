# Priscus dashboard

SvelteKit single-page app (Svelte 5, TypeScript). `pnpm build` writes `web/build/`, which `crates/server/build.rs` embeds in the server binary.

- `pnpm dev`: Vite dev server on :5173, proxying `/api` and `/healthz` to a server on `127.0.0.1:8080`. Set that server's `public_url` to `http://localhost:5173`, because logins check the `Origin`.
- `pnpm check`, `pnpm lint`, `pnpm test`: type check, prettier and eslint, vitest.
- `pnpm e2e`: builds everything, starts a temporary server on :18080 with the example report, and runs the Playwright smoke test.
