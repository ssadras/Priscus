import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));

const report = resolve(here, '../../../testdata/reports/full-v1.json');
const token = resolve(here, '../../test-results/server/host-token');

export default async function seed() {
  const body = JSON.parse(readFileSync(report, 'utf8'));
  body.generated_at = new Date().toISOString().replace(/\.\d+Z$/, 'Z');
  const response = await fetch('http://127.0.0.1:18080/api/v1/reports', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      Authorization: `Bearer ${readFileSync(token, 'utf8').trim()}`,
    },
    body: JSON.stringify(body),
  });
  if (!response.ok) throw new Error(`seeding the report failed: ${response.status}`);
}
