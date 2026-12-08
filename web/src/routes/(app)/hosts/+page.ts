import { get } from '#lib/api/client.ts';
import { readFilters } from '#lib/filters.ts';
import type { Host } from '#lib/api/types.gen.ts';

export const load = async ({ url }) => ({
  hosts: await get<Host[]>('/hosts', readFilters(url.searchParams)),
});
