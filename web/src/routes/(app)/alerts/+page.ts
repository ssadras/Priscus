import { get } from '#lib/api/client.ts';
import type { AlertRuleDetail, Ecosystem, Host } from '#lib/api/types.gen.ts';

export const load = async () => {
  const [rules, hosts, environments, ecosystems] = await Promise.all([
    get<AlertRuleDetail[]>('/alert-rules'),
    get<Host[]>('/hosts'),
    get<string[]>('/environments'),
    get<Ecosystem[]>('/ecosystems'),
  ]);
  return { rules, hosts, environments, ecosystems };
};
