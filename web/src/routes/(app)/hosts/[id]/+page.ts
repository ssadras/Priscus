import { get } from '#lib/api/client.ts';
import type { HostPackages } from '#lib/api/types.gen.ts';

export const load = async ({ params }) => ({
  packages: await get<HostPackages>(`/hosts/${params.id}/packages`),
});
