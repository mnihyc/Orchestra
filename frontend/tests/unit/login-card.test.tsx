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

it('draws every icon of the document\'s picture at the size the application draws its icons', () => {
  const cards = JSON.parse(readFileSync(file, 'utf8')) as Record<string, DocumentCards>;
  let icons = 0;
  for (const card of Object.values(cards)) {
    const markup = [card.card, ...Object.values(card.band), ...Object.values(card.check), ...Object.values(card.foot)].join('');
    for (const svg of markup.matchAll(/<svg\b[^>]*>/g)) {
      expect(svg[0]).not.toContain('width="24"');
      // The library's icons carry the application's size; the mark has its own, by its class.
      if (!svg[0].includes('lucide')) continue;
      icons += 1;
      expect(svg[0]).toContain('width="16"');
      expect(svg[0]).toContain('height="16"');
    }
  }
  expect(icons).toBeGreaterThan(0);
});
