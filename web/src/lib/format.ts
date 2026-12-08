import type { Counts, Drift, InstalledPackage } from './api/types.gen';

export const driftClasses: Drift[] = ['major', 'minor', 'patch', 'unknown', 'current'];

export function total(counts: Counts): number {
  return counts.current + counts.patch + counts.minor + counts.major + counts.unknown;
}

export function behind(counts: Counts): number {
  return counts.patch + counts.minor + counts.major;
}

export function formatCount(count: number): string {
  return new Intl.NumberFormat().format(count);
}

type Versions = Pick<InstalledPackage, 'version' | 'latest' | 'latest_in_major' | 'drift'>;

export function versionGap({ version, latest, latest_in_major, drift }: Versions): string {
  if (latest === null) return 'no upstream version';
  if (drift === 'current') return 'up to date';
  const inMajor = latest_in_major;
  if (inMajor !== null && inMajor !== version && inMajor !== latest) {
    return `${version} → ${inMajor}, ${latest} available`;
  }
  return `${version} → ${latest} (${drift})`;
}

const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
  ['year', 365 * 86400],
  ['month', 30 * 86400],
  ['day', 86400],
  ['hour', 3600],
  ['minute', 60],
];

export function relativeTime(iso: string, now = Date.now()): string {
  const seconds = (Date.parse(iso) - now) / 1000;
  const format = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto', style: 'short' });
  for (const [unit, size] of UNITS) {
    if (Math.abs(seconds) >= size) return format.format(Math.trunc(seconds / size), unit);
  }
  return format.format(0, 'second');
}

export function ageInDays(iso: string, now = Date.now()): number {
  return Math.floor((now - Date.parse(iso)) / 86_400_000);
}

export function absoluteTime(iso: string): string {
  return new Intl.DateTimeFormat(undefined, {
    dateStyle: 'medium',
    timeStyle: 'long',
  }).format(Date.parse(iso));
}

export function packageHref(ecosystem: string, name: string): string {
  return `/packages/${ecosystem}/${name.split('/').map(encodeURIComponent).join('/')}`;
}
