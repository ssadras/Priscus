import type { Drift, InstalledPackage } from './api/types.gen';
import { driftClasses } from './format';

export type SortKey = 'name' | 'drift' | 'behind';

export interface PackageFilter {
  text: string;
  drift: Drift | '';
  countedOnly: boolean;
}

export function filterPackages(packages: InstalledPackage[], filter: PackageFilter) {
  const text = filter.text.trim().toLowerCase();
  return packages.filter(
    (row) =>
      (text === '' || row.name.toLowerCase().includes(text)) &&
      (filter.drift === '' || row.drift === filter.drift) &&
      (!filter.countedOnly || row.counted),
  );
}

const comparators: Record<SortKey, (a: InstalledPackage, b: InstalledPackage) => number> = {
  name: (a, b) => a.name.localeCompare(b.name),
  drift: (a, b) => driftClasses.indexOf(a.drift) - driftClasses.indexOf(b.drift),
  behind: (a, b) => (b.releases_behind ?? -1) - (a.releases_behind ?? -1),
};

export function sortPackages(packages: InstalledPackage[], key: SortKey) {
  const compare = comparators[key];
  return packages.toSorted((a, b) => compare(a, b) || a.name.localeCompare(b.name));
}
