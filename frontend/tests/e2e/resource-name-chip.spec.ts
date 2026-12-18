/** In every list of resources a name's chip is as wide as its name, not as wide as the column it stands in: a chip across the whole Name column reads as a text field. */
import { expect, test } from '@playwright/test';
import { resourceFixtures } from '../../e2e/layout-fixtures.ts';
import { scenario, signIn } from './support';

/** What the chip adds to its name: its glyph, its gap and its padding. */
const CHROME = 64;

for (const kind of ['providers', 'agents', 'environments', 'templates', 'hosts', 'mcp', 'mounts', 'skills', 'pools']) {
  for (const width of [1440, 400]) test(`a name's chip hugs its name in the ${kind} list at ${width}px`, async ({ page }) => {
    await scenario(); await signIn(page);
    await page.setViewportSize({ width, height: width === 400 ? 860 : 900 });
    await resourceFixtures(page);
    await page.goto(`/resources/${kind}`);
    const chips = page.locator('[data-resource-name] .resource-chip');
    await expect(chips.first()).toBeVisible();
    const measured = await page.evaluate(() => [...document.querySelectorAll('[data-resource-name]')].slice(0, 5).flatMap((cell) => {
      const chip = cell.querySelector('.resource-chip');
      const name = chip?.querySelector('a, span.truncate');
      if (chip === null || name === null || name === undefined) return [];
      const range = document.createRange(); range.selectNodeContents(name);
      return [{ cell: cell.getBoundingClientRect().width, chip: chip.getBoundingClientRect().width, name: range.getBoundingClientRect().width, label: name.textContent }];
    }));
    expect(measured.length).toBeGreaterThan(0);
    for (const one of measured) expect(one.chip, `${one.label}: the chip is ${one.chip} wide in a cell of ${one.cell}, for a name of ${one.name}`).toBeLessThanOrEqual(Math.min(one.cell, one.name + CHROME) + 1);
  });
}
