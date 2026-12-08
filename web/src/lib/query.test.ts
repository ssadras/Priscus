import { expect, it } from 'vitest';
import { withParam } from './query';

it('sets, replaces and removes one parameter and keeps the others', () => {
  expect(withParam('?drift=major', 'q', 'ssl')).toBe('?drift=major&q=ssl');
  expect(withParam('?q=ssl&drift=major', 'q', 'zlib')).toBe('?q=zlib&drift=major');
  expect(withParam('?q=ssl&drift=major', 'q', '')).toBe('?drift=major');
  expect(withParam('', 'q', '')).toBe('?');
});
