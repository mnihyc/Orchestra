/** The first part of a language's words is its bundle and later parts are merged into it, in the build, where a part read from its file is not copied again. */
import { moduleParts, readWords } from 'virtual:orch-vocabulary';
import { afterEach, expect, it, vi } from 'vitest';

import { i18n, setLocale, startI18n } from '@/i18n';
import { prepareWords } from '@/i18n/wordRuntime';

afterEach(async () => { vi.unstubAllEnvs(); await setLocale('en'); });

/** The dotted key of the first word of a part. */
function firstKey(words: Record<string, unknown>, prefix = ''): string {
  for (const [name, value] of Object.entries(words)) {
    if (typeof value === 'object' && value !== null && !Array.isArray(value)) { const inner = firstKey(value as Record<string, unknown>, `${prefix}${name}.`); if (inner !== '') return inner; }
    else return `${prefix}${name}`;
  }
  return '';
}

it('keeps the first part\'s words and adds the next part\'s', { timeout: 60_000 }, async () => {
  vi.stubEnv('PROD', true);
  const part = Object.values(moduleParts)[0];
  if (part === undefined) throw new Error('The build holds no words part of a screen.');
  const leaf = firstKey(await readWords('zh-CN', part));
  await startI18n('zh-CN');
  expect(i18n.exists('common.tryAgain')).toBe(true);
  expect(i18n.exists(leaf)).toBe(false);
  await prepareWords(part, 'zh-CN');
  expect(i18n.exists(leaf)).toBe(true);
  expect(i18n.exists('common.tryAgain')).toBe(true);
});
