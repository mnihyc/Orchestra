/** A stray scroll of the whole page (the app 3 px up) is taken back; a page that is really taller than the window keeps its scroll. */
import { expect, it } from 'vitest';
import { putRootBack } from '@/shell/rootStaysPut';

it('takes back a scroll of a page that is only a few pixels taller than the window', () => {
  const root = { scrollTop: 3, scrollHeight: 903, clientHeight: 900 };
  expect(putRootBack(root)).toBe(true);
  expect(root.scrollTop).toBe(0);
});
it('leaves a page with real content below the window, and a page at rest', () => {
  const tall = { scrollTop: 300, scrollHeight: 1800, clientHeight: 900 };
  expect(putRootBack(tall)).toBe(false);
  expect(tall.scrollTop).toBe(300);
  expect(putRootBack({ scrollTop: 0, scrollHeight: 903, clientHeight: 900 })).toBe(false);
});
