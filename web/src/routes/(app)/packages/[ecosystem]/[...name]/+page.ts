import { get } from '#lib/api/client.ts';
import type { PackageDetail } from '#lib/api/types.gen.ts';

export const load = async ({ params }) => ({
  detail: await get<PackageDetail>(
    `/packages/${params.ecosystem}/${params.name.split('/').map(encodeURIComponent).join('/')}`,
  ),
});
