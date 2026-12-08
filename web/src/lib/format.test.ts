import { describe, expect, it } from 'vitest';
import { ageInDays, behind, packageHref, relativeTime, total, versionGap } from './format';

const counts = { current: 10, patch: 3, minor: 2, major: 1, unknown: 4 };

describe('counts', () => {
  it('counts everything, and only patch, minor and major as behind', () => {
    expect(total(counts)).toBe(20);
    expect(behind(counts)).toBe(6);
  });
});

describe('versionGap', () => {
  const cases = [
    {
      name: 'a newer major exists beyond the newest in the installed major',
      given: { version: '3.0.2', latest: '4.1.0', latest_in_major: '3.0.9', drift: 'major' },
      want: '3.0.2 → 3.0.9, 4.1.0 available',
    },
    {
      name: 'the latest is in the installed major',
      given: { version: '3.0.2', latest: '3.0.9', latest_in_major: '3.0.9', drift: 'patch' },
      want: '3.0.2 → 3.0.9 (patch)',
    },
    {
      name: 'installed is already the newest in its major',
      given: { version: '3.0.9', latest: '4.1.0', latest_in_major: '3.0.9', drift: 'major' },
      want: '3.0.9 → 4.1.0 (major)',
    },
    {
      name: 'up to date',
      given: { version: '1.2.3', latest: '1.2.3', latest_in_major: '1.2.3', drift: 'current' },
      want: 'up to date',
    },
    {
      name: 'no upstream data',
      given: { version: '1.2.3', latest: null, latest_in_major: null, drift: 'unknown' },
      want: 'no upstream version',
    },
  ] as const;

  for (const { name, given, want } of cases) {
    it(name, () => expect(versionGap(given)).toBe(want));
  }
});

describe('relativeTime', () => {
  const now = Date.parse('2026-12-06T12:00:00Z');

  it('uses the largest whole unit, in the past and the future', () => {
    expect(relativeTime('2026-12-06T09:00:00Z', now)).toMatch(/^3 h/);
    expect(relativeTime('2026-12-04T11:00:00Z', now)).toMatch(/^2 days? ago$/);
    expect(relativeTime('2026-12-06T12:10:00Z', now)).toMatch(/^in 10 min/);
  });

  it('says now for a moment ago', () => {
    expect(relativeTime('2026-12-06T11:59:50Z', now)).toBe('now');
  });
});

describe('ageInDays', () => {
  const now = Date.parse('2026-12-06T12:00:00Z');

  it('counts whole days', () => {
    expect(ageInDays('2026-11-28T12:00:00Z', now)).toBe(8);
    expect(ageInDays('2026-11-29T12:00:01Z', now)).toBe(6);
  });
});

describe('packageHref', () => {
  it('keeps the slash of scoped npm names and encodes the rest', () => {
    expect(packageHref('npm', '@types/node')).toBe('/packages/npm/%40types/node');
  });
});
