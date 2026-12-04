/** The count on the round button: only rows that came below a reader who left the end. */
import { describe, expect, it } from 'vitest';

import { rowsBelow } from '@/features/timeline/rows';

describe('the rows that came below a reader who left the end', () => {
  const keys = (...names: string[]) => names.map((key) => ({ key }));
  it('counts the rows after the last one the reader had in view at the end', () => {
    expect(rowsBelow(keys('a', 'b', 'c', 'd'), 'b')).toBe(2);
    expect(rowsBelow(keys('a', 'b'), 'b')).toBe(0);
  });
  it('counts nothing for rows that came in above, or when the row is gone or was never seen', () => {
    expect(rowsBelow(keys('older', 'a', 'b'), 'b')).toBe(0);
    expect(rowsBelow(keys('a', 'b'), 'gone')).toBe(0);
    expect(rowsBelow(keys('a', 'b'), null)).toBe(0);
  });
});
