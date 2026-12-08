import type { Drift, Effect, NewRule, NewScope, RuleDetail, ScopeDetail } from './api/types.gen';

export type RuleKind = Effect['kind'];

export const ruleKinds: RuleKind[] = ['ignore', 'pin', 'snooze'];

/** Classes an ignore rule can name; `current` and `unknown` have nothing to hide. */
export const ignorableClasses: Drift[] = ['major', 'minor', 'patch'];

export type ScopeChoice = 'source' | 'host' | 'environment' | 'owned';

/** The installed row a rule is created from. */
export interface RuleTarget {
  ecosystem: string;
  name: string;
  version: string;
  latest: string | null;
  hostId: number;
  hostName: string;
  environment: string | null;
  sourceId: number;
}

export interface RuleForm {
  kind: RuleKind;
  classes: Drift[];
  range: string;
  /** A `YYYY-MM-DD` date, or empty. */
  until: string;
  untilNewer: boolean;
  scope: ScopeChoice;
  reason: string;
}

/** The installed major as a pin range: `3.0.2` and `1:3.0.2-1` give `3.*`. */
export function defaultPinRange(version: string): string {
  const major = /^(?:\d+[:!])?(\d+)/.exec(version)?.[1];
  return major === undefined ? '' : `${major}.*`;
}

/** The end of the given local day, as the UTC timestamp the API takes. */
export function endOfDay(date: string): string {
  return new Date(`${date}T23:59:59`).toISOString();
}

function newScope(choice: ScopeChoice, target: RuleTarget): NewScope {
  switch (choice) {
    case 'source':
      return { kind: 'source', source_id: target.sourceId };
    case 'host':
      return { kind: 'host', host_id: target.hostId };
    case 'environment':
      return { kind: 'environment', name: target.environment ?? '' };
    case 'owned':
      return { kind: 'owned' };
  }
}

function effectOf(form: RuleForm, target: RuleTarget): Effect {
  switch (form.kind) {
    case 'ignore':
      return { kind: 'ignore', classes: form.classes.length > 0 ? form.classes : null };
    case 'pin':
      return { kind: 'pin', range: form.range.trim() };
    case 'snooze':
      return {
        kind: 'snooze',
        until: form.until ? endOfDay(form.until) : null,
        until_latest: form.untilNewer ? target.latest : null,
      };
  }
}

export function newRule(target: RuleTarget, form: RuleForm): NewRule {
  return {
    ecosystem: target.ecosystem,
    package: target.name,
    scope: newScope(form.scope, target),
    effect: effectOf(form, target),
    reason: form.reason.trim() || null,
  };
}

const shortDate = (iso: string) => new Date(iso).toLocaleDateString();

export function describeEffect(effect: Effect, formatDate = shortDate): string {
  switch (effect.kind) {
    case 'ignore':
      return effect.classes ? `ignore ${effect.classes.join(', ')}` : 'ignore';
    case 'pin':
      return `pin ${effect.range}`;
    case 'snooze': {
      const ends = [
        effect.until ? formatDate(effect.until) : null,
        effect.until_latest ? `a version newer than ${effect.until_latest}` : null,
      ];
      return `snooze until ${ends.filter(Boolean).join(' or ')}`;
    }
  }
}

export function describeScope(scope: ScopeDetail): { text: string; href: string | null } {
  switch (scope.kind) {
    case 'owned':
      return { text: "all of the author's hosts", href: null };
    case 'environment':
      return { text: `environment ${scope.name}`, href: null };
    case 'host':
      return { text: scope.name, href: `/hosts/${scope.id}` };
    case 'source':
      return { text: `${scope.host_name}: ${scope.label}`, href: `/hosts/${scope.host_id}` };
  }
}

export function filterRules(rules: RuleDetail[], filter: { kind: RuleKind | ''; text: string }) {
  const text = filter.text.trim().toLowerCase();
  return rules.filter(
    (rule) =>
      (filter.kind === '' || rule.effect.kind === filter.kind) &&
      rule.package.toLowerCase().includes(text),
  );
}
