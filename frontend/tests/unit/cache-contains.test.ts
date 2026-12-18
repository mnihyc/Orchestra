/** Whether a row lies anywhere in a held answer: in a list, under another row, in a list a row carries, among a page's private rows. */
import { expect, it } from 'vitest';
import { contains } from '@/api/cache';

it('finds a row by its id wherever the answer holds it', () => {
  expect(contains({ id: 'a' }, 'a')).toBe(true);
  expect(contains([{ id: 'a' }, { id: 'b' }], 'b')).toBe(true);
  expect(contains({ page: { rows: [{ id: 'a', children: [{ id: 'deep' }] }] } }, 'deep')).toBe(true);
  expect(contains({ nodes: [{ id: 'a' }], ancestors: [[{ id: 'nested' }]] }, 'nested')).toBe(true);
});

it('finds a row among the private rows a list carries beside its entries', () => {
  const list = Object.assign([{ id: 'a' }], { privateRows: [{ id: 'hidden' }] });
  expect(contains(list, 'hidden')).toBe(true);
  expect(contains(list, 'a')).toBe(true);
  expect(contains(list, 'other')).toBe(false);
});

it('says no for an answer that does not hold it, whatever the answer is made of', () => {
  expect(contains({ id: 'a', rows: [{ id: 'b' }] }, 'c')).toBe(false);
  expect(contains(undefined, 'a')).toBe(false);
  expect(contains(null, 'a')).toBe(false);
  expect(contains('a', 'a')).toBe(false);
  expect(contains(['a', 1, null, { name: 'a' }], 'a')).toBe(false);
  // An id that is only a value of another field is not a row.
  expect(contains({ parent: 'a', rows: [{ id: 'b', parent_id: 'a' }] }, 'a')).toBe(false);
});

it('does not read what an object only inherits', () => {
  const inherited = Object.create({ rows: [{ id: 'a' }] }) as Record<string, unknown>;
  expect(contains(inherited, 'a')).toBe(false);
});
