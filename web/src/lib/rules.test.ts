import { describe, expect, it } from 'vitest';
import type { Effect, RuleDetail } from './api/types.gen';
import {
  defaultPinRange,
  describeEffect,
  endOfDay,
  filterRules,
  newRule,
  type RuleForm,
  type RuleTarget,
} from './rules';

const target: RuleTarget = {
  ecosystem: 'pypi',
  name: 'django',
  version: '4.2.1',
  latest: '5.1.0',
  hostId: 7,
  hostName: 'web-01',
  environment: 'cloud',
  sourceId: 31,
};

const form: RuleForm = {
  kind: 'ignore',
  classes: [],
  range: '',
  until: '',
  untilNewer: false,
  scope: 'host',
  reason: '',
};

describe('defaultPinRange', () => {
  it('pins the installed major', () => {
    const cases: [string, string][] = [
      ['4.2.1', '4.*'],
      ['1:3.0.2-1', '3.*'],
      ['1!2.0', '2.*'],
      ['0.9', '0.*'],
      ['latest', ''],
    ];
    for (const [version, range] of cases) {
      expect(defaultPinRange(version), version).toBe(range);
    }
  });
});

describe('newRule', () => {
  it('names the scope by its id or environment', () => {
    const scopes = {
      source: { kind: 'source', source_id: 31 },
      host: { kind: 'host', host_id: 7 },
      environment: { kind: 'environment', name: 'cloud' },
      owned: { kind: 'owned' },
    } as const;
    for (const [choice, scope] of Object.entries(scopes)) {
      const body = newRule(target, { ...form, scope: choice as RuleForm['scope'] });
      expect(body.scope, choice).toEqual(scope);
    }
  });

  it('builds each effect from its own fields', () => {
    const effect = (changes: Partial<RuleForm>) => newRule(target, { ...form, ...changes }).effect;
    expect(effect({})).toEqual({ kind: 'ignore', classes: null });
    expect(effect({ classes: ['major'] })).toEqual({ kind: 'ignore', classes: ['major'] });
    expect(effect({ kind: 'pin', range: ' 4.* ' })).toEqual({ kind: 'pin', range: '4.*' });
    expect(effect({ kind: 'snooze', untilNewer: true })).toEqual({
      kind: 'snooze',
      until: null,
      until_latest: '5.1.0',
    });
  });

  it('turns a snooze date into the end of that local day', () => {
    const end = new Date(endOfDay('2026-12-31'));
    expect([end.getFullYear(), end.getMonth(), end.getDate(), end.getHours()]).toEqual([
      2026, 11, 31, 23,
    ]);
  });

  it('drops a blank reason', () => {
    expect(newRule(target, { ...form, reason: '  ' }).reason).toBeNull();
    expect(newRule(target, { ...form, reason: ' held back ' }).reason).toBe('held back');
  });
});

describe('describeEffect', () => {
  it('says what each rule does', () => {
    const cases: [Effect, string][] = [
      [{ kind: 'ignore', classes: null }, 'ignore'],
      [{ kind: 'ignore', classes: ['major', 'minor'] }, 'ignore major, minor'],
      [{ kind: 'pin', range: '3.*' }, 'pin 3.*'],
      [
        { kind: 'snooze', until: '2026-12-31T23:59:59Z', until_latest: '2.0' },
        'snooze until 2026-12-31 or a version newer than 2.0',
      ],
    ];
    for (const [effect, text] of cases) {
      expect(describeEffect(effect, (iso) => iso.slice(0, 10))).toBe(text);
    }
  });
});

describe('filterRules', () => {
  const rule = (name: string, effect: Effect) => ({ package: name, effect }) as RuleDetail;
  const rules = [
    rule('django', { kind: 'pin', range: '4.*' }),
    rule('flask', { kind: 'ignore', classes: null }),
    rule('Django-ninja', { kind: 'ignore', classes: null }),
  ];
  const names = (found: RuleDetail[]) => found.map((r) => r.package);

  it('filters by kind and package name together', () => {
    expect(names(filterRules(rules, { kind: '', text: ' DJANGO' }))).toEqual([
      'django',
      'Django-ninja',
    ]);
    expect(names(filterRules(rules, { kind: 'ignore', text: 'django' }))).toEqual(['Django-ninja']);
  });
});
