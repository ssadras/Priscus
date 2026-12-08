import { get } from '#lib/api/client.ts';
import type { Overview } from '#lib/api/types.gen.ts';

export const load = async ({ url }) => ({
  overview: await get<Overview>('/overview', Object.fromEntries(url.searchParams)),
});
