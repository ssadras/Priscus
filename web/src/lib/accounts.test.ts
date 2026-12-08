import { describe as suite, expect, it } from 'vitest';
import { passwordProblem, timeZones, withOwner, withoutOwner } from './accounts';

const ada = { id: 1, name: 'Ada' };
const bob = { id: 2, name: 'Bob' };

suite('passwordProblem', () => {
  it.each([
    ['short', 'short', 'The password needs at least 10 characters.'],
    ['a long enough one', 'a different one!!', 'The two passwords differ.'],
    ['a long enough one', 'a long enough one', null],
  ])('%s / %s', (password, confirmation, expected) => {
    expect(passwordProblem(password, confirmation)).toBe(expected);
  });
});

suite('owners', () => {
  it('adds an owner once', () => {
    expect(withOwner([ada], bob)).toEqual([ada, bob]);
    expect(withOwner([ada, bob], bob)).toEqual([ada, bob]);
  });

  it('removes an owner but never the last one', () => {
    expect(withoutOwner([ada, bob], 1)).toEqual([bob]);
    expect(withoutOwner([bob], 2)).toEqual([bob]);
  });
});

suite('timeZones', () => {
  it('includes UTC and the current zone, sorted', () => {
    const zones = timeZones('Mars/Olympus');
    expect(zones).toContain('UTC');
    expect(zones).toContain('Mars/Olympus');
    expect(zones).toEqual([...zones].sort());
  });
});
