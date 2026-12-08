import { get } from '#lib/api/client.ts';
import type { ApiToken } from '#lib/api/types.gen.ts';

export const load = async () => ({ tokens: await get<ApiToken[]>('/me/tokens') });
