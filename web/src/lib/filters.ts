import type { Drift, Filters, Relation } from './api/types.gen';
import { driftClasses } from './format';

export const relations: Relation[] = ['mine', 'co-owned', 'public'];

export const filterFields = ['environment', 'access', 'ecosystem', 'drift', 'q'] as const;
export type FilterField = (typeof filterFields)[number];

/** The filters in a page URL. Values the API would reject are left out, so a stale link still loads. */
export function readFilters(params: { get(name: string): string | null }): Filters {
  const filters: Filters = {};
  const text = (field: FilterField) => params.get(field) || undefined;
  const environment = text('environment');
  const ecosystem = text('ecosystem');
  const q = text('q');
  const access = relations.find((relation) => relation === params.get('access'));
  const drift = driftClasses.find((known: Drift) => known === params.get('drift'));
  if (environment) filters.environment = environment;
  if (access) filters.access = access;
  if (ecosystem) filters.ecosystem = ecosystem;
  if (drift) filters.drift = drift;
  if (q) filters.q = q;
  return filters;
}
