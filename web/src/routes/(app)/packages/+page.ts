import { get } from '#lib/api/client.ts';
import { readFilters } from '#lib/filters.ts';
import type { PackagePage } from '#lib/api/types.gen.ts';

export const load = async ({ url }) => ({
  first: await get<PackagePage>('/packages', readFilters(url.searchParams)),
});
