import { get } from '#lib/api/client.ts';
import type { RuleDetail } from '#lib/api/types.gen.ts';

export const load = async () => ({
  rules: await get<RuleDetail[]>('/rules'),
});
