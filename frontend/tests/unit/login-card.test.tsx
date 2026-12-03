/** The sign-in document's card is what the sign-in picture renders now, in both languages. */
import { readFileSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { expect, it } from 'vitest';

import { type DocumentCards, renderDocumentCards } from '@/features/auth/loginDocumentCard';

const file = resolve(import.meta.dirname, '../../build/login-card.json');
const catalogue = (locale: string): unknown => JSON.parse(readFileSync(resolve(import.meta.dirname, `../../src/i18n/${locale}.json`), 'utf8'));

it('keeps the document\'s card equal to the picture the sign-in screen draws', async () => {
  const now: Record<string, DocumentCards> = {};
  for (const locale of ['en', 'zh-CN'] as const) now[locale] = await renderDocumentCards(locale, catalogue(locale));
  if (process.env.ORCH_WRITE_LOGIN_CARD === '1') { writeFileSync(file, JSON.stringify(now, null, 1) + '\n'); return; }
  expect(JSON.parse(readFileSync(file, 'utf8')), 'build/login-card.json is stale: run `npm run generate:login-card`').toEqual(now);
});
