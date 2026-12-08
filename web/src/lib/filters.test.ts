import { expect, it } from 'vitest';
import { readFilters } from './filters';
import { withParam } from './query';

const read = (search: string) => readFilters(new URLSearchParams(search));

it('reads every filter from the query string', () => {
  expect(read('?environment=prod&access=co-owned&ecosystem=pypi&drift=major&q=ssl')).toEqual({
    environment: 'prod',
    access: 'co-owned',
    ecosystem: 'pypi',
    drift: 'major',
    q: 'ssl',
  });
});

it('leaves out empty, unknown and unrelated parameters', () => {
  expect(read('')).toEqual({});
  expect(read('?environment=&q=')).toEqual({});
  expect(read('?access=everyone&drift=huge&cursor=abc&limit=5')).toEqual({});
});

it('round-trips through withParam', () => {
  let search = withParam('', 'environment', 'prod');
  search = withParam(search, 'drift', 'minor');
  expect(read(search)).toEqual({ environment: 'prod', drift: 'minor' });
  expect(read(withParam(search, 'drift', ''))).toEqual({ environment: 'prod' });
});

it('keeps text that needs escaping intact', () => {
  expect(read(withParam('', 'q', 'a&b c=d')).q).toBe('a&b c=d');
});
