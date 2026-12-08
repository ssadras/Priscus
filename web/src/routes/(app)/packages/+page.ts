import { get } from '#lib/api/client.ts';
import type { PackagePage } from '#lib/api/types.gen.ts';

export const load = async ({ url }) => ({
  first: await get<PackagePage>('/packages', Object.fromEntries(url.searchParams)),
});
