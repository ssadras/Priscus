import { get } from '#lib/api/client.ts';
import type { Host } from '#lib/api/types.gen.ts';

export const load = async () => {
  const hosts = await get<Host[]>('/hosts');
  return { owned: hosts.filter((host) => host.relation !== 'public') };
};
