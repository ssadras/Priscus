import type { AlertRuleSettings, Layout, MinDrift, Timing } from './api/types.gen';
import { endOfDay } from './rules.ts';

export const minDrifts: MinDrift[] = ['patch', 'minor', 'major'];
export const timings: Timing[] = ['immediate', 'daily', 'weekly'];
export const layouts: Layout[] = ['host', 'package'];

export type HostsChoice = 'visible' | 'mine' | 'chosen';

export interface AlertForm {
  name: string;
  hosts: HostsChoice;
  chosenHosts: number[];
  chosenEnvironments: string[];
  /** Empty means every ecosystem. */
  ecosystems: string[];
  /** One `ecosystem:name` per line; empty means every package. */
  packages: string;
  minDrift: MinDrift;
  includeStale: boolean;
  timing: Timing;
  layout: Layout;
  /** A `YYYY-MM-DD` date, or empty. */
  mutedUntil: string;
}

export function blankForm(): AlertForm {
  return {
    name: '',
    hosts: 'mine',
    chosenHosts: [],
    chosenEnvironments: [],
    ecosystems: [],
    packages: '',
    minDrift: 'major',
    includeStale: true,
    timing: 'weekly',
    layout: 'host',
    mutedUntil: '',
  };
}

/** The local calendar day of an RFC 3339 time, as `YYYY-MM-DD`. */
function localDate(time: string): string {
  const at = new Date(time);
  const month = String(at.getMonth() + 1).padStart(2, '0');
  const day = String(at.getDate()).padStart(2, '0');
  return `${at.getFullYear()}-${month}-${day}`;
}

export function formOf(settings: AlertRuleSettings): AlertForm {
  const { hosts } = settings;
  return {
    name: settings.name,
    hosts: hosts.kind,
    chosenHosts: hosts.kind === 'chosen' ? hosts.hosts : [],
    chosenEnvironments: hosts.kind === 'chosen' ? hosts.environments : [],
    ecosystems: settings.ecosystems,
    packages: settings.packages.join('\n'),
    minDrift: settings.min_drift,
    includeStale: settings.include_stale,
    timing: settings.timing,
    layout: settings.layout,
    mutedUntil: settings.muted_until ? localDate(settings.muted_until) : '',
  };
}

export function packageLines(text: string): string[] {
  return text
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line !== '');
}

/** The form is complete: it has a name, and chosen hosts or environments when it asks for them. */
export function canSave(form: AlertForm): boolean {
  const chosen = form.chosenHosts.length + form.chosenEnvironments.length > 0;
  return form.name.trim() !== '' && (form.hosts !== 'chosen' || chosen);
}

export function settingsOf(form: AlertForm): AlertRuleSettings {
  return {
    name: form.name.trim(),
    hosts:
      form.hosts === 'chosen'
        ? { kind: 'chosen', hosts: form.chosenHosts, environments: form.chosenEnvironments }
        : { kind: form.hosts },
    ecosystems: form.ecosystems,
    packages: packageLines(form.packages),
    min_drift: form.minDrift,
    include_stale: form.includeStale,
    timing: form.timing,
    layout: form.layout,
    muted_until: form.mutedUntil === '' ? null : endOfDay(form.mutedUntil),
  };
}

const timingText: Record<Timing, string> = {
  immediate: 'right away',
  daily: 'in a daily digest',
  weekly: 'in a weekly digest',
};

/** One line saying what a rule watches and when it mails. */
export function describeRule(settings: AlertRuleSettings): string {
  const hosts = {
    visible: 'all visible hosts',
    mine: 'my hosts',
    chosen: 'chosen hosts',
  }[settings.hosts.kind];
  const drift =
    settings.min_drift === 'patch'
      ? 'Any drift'
      : `${settings.min_drift.charAt(0).toUpperCase()}${settings.min_drift.slice(1)} drift or worse`;
  const what = settings.include_stale ? `${drift} and stale hosts` : drift;
  return `${what} on ${hosts}, ${timingText[settings.timing]}`;
}
