/** A restore plan counts both what it puts back and what it removes. */
import { expect, it } from 'vitest';

import { restoreCountWords } from '@/features/source/words';
import { i18n, setLocale } from '@/i18n';

const paths = (...actions: ('add' | 'change' | 'remove')[]) => actions.map((action) => ({ action }));

it('says removed files, restored files, and both', async () => {
  await setLocale('en');
  const t = i18n.t.bind(i18n);
  expect(restoreCountWords(t, paths('remove', 'remove'))).toBe('2 files will be removed');
  expect(restoreCountWords(t, paths('change'))).toBe('1 file will be restored');
  expect(restoreCountWords(t, paths('add', 'change', 'remove'))).toBe('2 files will be restored · 1 removed');
  expect(restoreCountWords(t, paths('change', 'remove', 'remove'))).toBe('1 file will be restored · 2 removed');
});
