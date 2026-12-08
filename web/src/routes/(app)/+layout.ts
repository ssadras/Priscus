import type { Ecosystem, Status, User } from '#lib/api/types.gen.ts';
import { get } from '#lib/api/client.ts';

export const load = async () => {
  const [user, ecosystems, environments, status] = await Promise.all([
    get<User>('/me'),
    get<Ecosystem[]>('/ecosystems'),
    get<string[]>('/environments'),
    get<Status>('/status').catch(() => null),
  ]);
  return { user, ecosystems, environments, status };
};
