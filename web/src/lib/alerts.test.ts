import { describe, expect, it } from 'vitest';
import type { AlertRuleSettings } from './api/types.gen';
import { blankForm, canSave, describeRule, formOf, packageLines, settingsOf } from './alerts';

const weekly: AlertRuleSettings = {
  name: 'Weekly summary',
  hosts: { kind: 'mine' },
  ecosystems: [],
  packages: [],
  min_drift: 'major',
  include_stale: true,
  timing: 'weekly',
  layout: 'host',
  muted_until: null,
};

describe('alert forms', () => {
  it('round-trips settings through the form', () => {
    const chosen: AlertRuleSettings = {
      ...weekly,
      hosts: { kind: 'chosen', hosts: [3, 4], environments: ['cloud'] },
      ecosystems: ['deb'],
      packages: ['deb:curl', 'pypi:django'],
      layout: 'package',
    };
    for (const settings of [weekly, chosen]) {
      expect(settingsOf(formOf(settings))).toEqual(settings);
    }
  });

  it('keeps the chosen hosts out of other host choices', () => {
    const form = { ...blankForm(), name: 'x', chosenHosts: [1], hosts: 'visible' as const };
    expect(settingsOf(form).hosts).toEqual({ kind: 'visible' });
  });

  it('turns a mute date into the end of that local day', () => {
    const form = { ...formOf(weekly), mutedUntil: '2030-03-01' };
    const muted = settingsOf(form).muted_until;
    expect(new Date(muted ?? '').getDate()).toBe(1);
    expect(formOf(settingsOf(form)).mutedUntil).toBe('2030-03-01');
  });

  it('reads one package per line and skips blank lines', () => {
    expect(packageLines(' deb:curl \n\n pypi:django\n')).toEqual(['deb:curl', 'pypi:django']);
  });

  it('needs a name, and a host or environment when hosts are chosen', () => {
    const cases = [
      { patch: { name: '' }, want: false },
      { patch: { name: '  ' }, want: false },
      { patch: { name: 'x' }, want: true },
      { patch: { name: 'x', hosts: 'chosen' as const }, want: false },
      { patch: { name: 'x', hosts: 'chosen' as const, chosenEnvironments: ['cloud'] }, want: true },
    ];
    for (const { patch, want } of cases) {
      expect(canSave({ ...blankForm(), ...patch })).toBe(want);
    }
  });

  it('describes a rule in one line', () => {
    expect(describeRule(weekly)).toBe(
      'Major drift or worse and stale hosts on my hosts, in a weekly digest',
    );
    expect(
      describeRule({
        ...weekly,
        min_drift: 'patch',
        include_stale: false,
        timing: 'immediate',
        hosts: { kind: 'visible' },
      }),
    ).toBe('Any drift on all visible hosts, right away');
  });
});
