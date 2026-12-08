import { get } from '#lib/api/client.ts';
import type { Host } from '#lib/api/types.gen.ts';

export const load = async ({ url }) => ({
  hosts: await get<Host[]>('/hosts', Object.fromEntries(url.searchParams)),
});
