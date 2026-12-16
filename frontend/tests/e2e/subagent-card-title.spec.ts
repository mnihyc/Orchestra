/** A native sub-agent's name stands on its compact row (one line; its whole name in its tooltip and its label) and its icons stay level with it, and pressing it opens the sub-agent's own conversation under that name. */
import { expect, test, type Locator } from '@playwright/test';
import { caption } from '../../e2e/capture/open.ts';
import { prepareLayoutRoute, resourceFixtures, signInScreenRoute } from '../../e2e/layout-fixtures.ts';
import { id } from '../doubles/fixtures.ts';
import { ACME, scenario } from './support.ts';

async function wholeTitle(title: Locator, button: Locator) {
  await expect.poll(() => title.evaluate((element) => element.scrollHeight > element.clientHeight)).toBe(false);
  const firstLine = await title.evaluate((element) => element.getBoundingClientRect().top + Number.parseFloat(getComputedStyle(element).lineHeight) / 2);
  for (const icon of await button.locator('svg').all()) {
    const centre = await icon.evaluate((element) => { const box = element.getBoundingClientRect(); return box.top + box.height / 2; });
    const typography = await title.evaluate((element) => ({ titleLine: getComputedStyle(element).lineHeight, titleTop: element.getBoundingClientRect().top, buttonLine: element.parentElement === null ? null : getComputedStyle(element.parentElement).lineHeight, iconRowHeight: element.previousElementSibling?.getBoundingClientRect().height }));
    expect(Math.abs(centre - firstLine), JSON.stringify({ centre, firstLine, typography })).toBeLessThan(1);
  }
}
for (const width of [400, 1440] as const) for (const theme of ['light', 'dark'] as const) for (const locale of ['en', 'zh-CN'] as const) {
  test(`the complete sub-agent title stays on its card ${width}/${theme}/${locale}`, async ({ page }, info) => {
    await scenario(); await resourceFixtures(page); await signInScreenRoute(page, { width, theme, locale });
    const row = { pattern: '/thread/$threadId', url: `/thread/${ACME.mainThread}`, fixture: 'background-held' } as const;
    await prepareLayoutRoute(page, row); await page.goto(row.url);
    // A run's work stands folded under its one line ("Worked for…"); the card is in the opened line.
    const folds = page.locator('[data-work] button[data-fold][aria-expanded="false"]');
    await expect(folds.first()).toBeVisible();
    for (let closed = await folds.count(); closed > 0; closed -= 1) await folds.first().click();
    const card = page.locator(`[data-step="${id(0x84, 4)}"]`);
    const disclosure = card.locator('[data-tool-row] > button').first();
    // The row is one line: the name stands in it (cut by the width where it must be, whole in its tooltip), and the row's label says "Sub-agent <name>".
    const name = 'Authentication and session reviewer';
    const title = disclosure.locator('[data-subagent-task]');
    await expect(title).toHaveText(name);
    await expect(title).toHaveAttribute('data-overflow-text', name);
    await expect(disclosure).toHaveAttribute('aria-label', new RegExp(`^${caption('@timeline.step.subagent', locale).replace('{{name}}', name).replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}`));
    await wholeTitle(title, disclosure);
    await info.attach('sub-agent-card', { body: await card.screenshot({ animations: 'disabled' }), contentType: 'image/png' });
    // Pressing the row (its leading icon, clear of the floating Jump to latest control) shows the sub-agent's own conversation.
    await disclosure.locator('svg').first().click();
    const lane = page.locator('[data-conversation-lane="subagent"]');
    await expect(lane).toBeVisible(); await expect(lane).toContainText(name);
    await info.attach('sub-agent-conversation', { body: await page.screenshot({ animations: 'disabled' }), contentType: 'image/png' });
  });
}
