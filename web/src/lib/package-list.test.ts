import { describe, expect, it } from 'vitest';
import type { Drift, InstalledPackage } from './api/types.gen';
import { filterPackages, sortPackages } from './package-list';

function row(name: string, drift: Drift, releases_behind: number | null, counted = true) {
  return { name, drift, releases_behind, counted } as InstalledPackage;
}

const packages = [
  row('openssl', 'minor', 2),
  row('bash', 'current', 0),
  row('libssl3', 'major', 9, false),
  row('zlib', 'unknown', null),
];
const names = (rows: InstalledPackage[]) => rows.map((r) => r.name);

describe('filterPackages', () => {
  const none = { text: '', drift: '' as const, countedOnly: false };

  it('matches the name case-insensitively', () => {
    expect(names(filterPackages(packages, { ...none, text: ' SSL' }))).toEqual([
      'openssl',
      'libssl3',
    ]);
  });

  it('combines the drift class and the counted toggle', () => {
    expect(names(filterPackages(packages, { ...none, drift: 'major' }))).toEqual(['libssl3']);
    expect(names(filterPackages(packages, { ...none, countedOnly: true }))).toEqual([
      'openssl',
      'bash',
      'zlib',
    ]);
  });
});

describe('sortPackages', () => {
  it('puts the worst drift first', () => {
    expect(names(sortPackages(packages, 'drift'))).toEqual(['libssl3', 'openssl', 'zlib', 'bash']);
  });

  it('puts the most releases behind first and unknown last', () => {
    expect(names(sortPackages(packages, 'behind'))).toEqual(['libssl3', 'openssl', 'bash', 'zlib']);
  });

  it('sorts by name', () => {
    expect(names(sortPackages(packages, 'name'))).toEqual(['bash', 'libssl3', 'openssl', 'zlib']);
  });
});
