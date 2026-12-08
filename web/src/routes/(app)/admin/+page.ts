import { error } from '@sveltejs/kit';
import { get } from '#lib/api/client.ts';
import type { AdminUser, OrphanHost } from '#lib/api/types.gen.ts';

export const load = async ({ parent }) => {
  const { user } = await parent();
  if (!user.is_admin) error(403, 'Only administrators can open this page.');
  const [users, orphans] = await Promise.all([
    get<AdminUser[]>('/admin/users'),
    get<OrphanHost[]>('/admin/orphan-hosts'),
  ]);
  return { users, orphans };
};
