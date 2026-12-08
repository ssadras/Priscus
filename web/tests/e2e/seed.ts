import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));

const report = resolve(here, '../../../testdata/reports/full-v1.json');
const serverDir = resolve(here, '../../test-results/server');

interface Report {
  generated_at: string;
  host: { hostname: string; environment: string };
  sources: { packages: { name: string }[] }[];
}

async function submit(tokenFile: string, change: (body: Report) => void) {
  const body: Report = JSON.parse(readFileSync(report, 'utf8'));
  body.generated_at = new Date().toISOString().replace(/\.\d+Z$/, 'Z');
  change(body);
  const response = await fetch('http://127.0.0.1:18080/api/v1/reports', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Authorization: `Bearer ${readFileSync(resolve(serverDir, tokenFile), 'utf8').trim()}`,
    },
    body: JSON.stringify(body),
  });
  if (!response.ok) throw new Error(`seeding ${tokenFile} failed: ${response.status}`);
}

export default async function seed() {
  await submit('host-token', () => {});
  // A second host in another environment with nothing behind: only the current `bash`.
  await submit('host-token-db-01', (body) => {
    body.host.hostname = 'db-01';
    body.host.environment = 'staging';
    body.sources = body.sources.slice(0, 1).map((source) => ({
      ...source,
      packages: source.packages.filter((p) => p.name === 'bash'),
    }));
  });
}
