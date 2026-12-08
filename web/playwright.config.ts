import { defineConfig } from '@playwright/test';

const origin = 'http://127.0.0.1:18080';

export default defineConfig({
  testDir: 'tests/e2e',
  globalSetup: './tests/e2e/seed.ts',
  use: { baseURL: origin },
  webServer: {
    command: 'tests/e2e/serve.sh',
    url: `${origin}/healthz`,
    timeout: 300_000,
  },
});
