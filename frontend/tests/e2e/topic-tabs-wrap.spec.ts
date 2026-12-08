/** Topic tabs wrap in the actual pane: every destination stays in view on as many rows as the room asks, and none waits behind a menu. */
import { expect, test, type Locator } from '@playwright/test';
import { caption } from '../../e2e/capture/open.ts';
import { signInScreenRoute } from '../../e2e/layout-fixtures.ts';
import { ACME, scenario } from './support.ts';

/** Every tab is drawn whole inside the list, across and down. */
async function allInList(list: Locator, tabs: Locator) {
  await expect.poll(async () => {
    const room = await list.boundingBox();
    if (room === null) return false;
    for (const tab of await tabs.all()) {
      const box = await tab.boundingBox();
      if (box === null || box.x < room.x - 1 || box.x + box.width > room.x + room.width + 1 || box.y < room.y - 1 || box.y + box.height > room.y + room.height + 1) return false;
    }
    return true;
  }).toBe(true);
}
const rowsOf = (tabs: Locator) => tabs.evaluateAll((items) => new Set(items.map((item) => Math.round(item.getBoundingClientRect().top))).size);

for (const width of [400, 1440] as const) for (const theme of ['light', 'dark'] as const) for (const locale of ['en', 'zh-CN'] as const) {
  test(`topic tabs stay in view, wrapped where the room is narrow ${width}/${theme}/${locale}`, async ({ page }) => {
    await scenario(); await signInScreenRoute(page, { width, theme, locale }); await page.goto(`/topic/${ACME.fixLogin}`);
    const list = page.getByRole('tablist', { name: caption('@places.topic.sections', locale), exact: true });
    const strip = page.locator('[data-navigation-strip="tabs"]').filter({ has: list });
    const tabs = list.getByRole('tab');
    // All seven are tabs a person sees: none hidden, no More at the row's end, nothing to scroll sideways for.
    await expect(tabs).toHaveCount(7);
    await expect(list.getByRole('tab', { includeHidden: true })).toHaveCount(7);
    for (const tab of await tabs.all()) await expect(tab).toBeVisible();
    await expect(strip.getByRole('button')).toHaveCount(0);
    await allInList(list, tabs);
    expect(await list.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true);
    // The seven names fit one row of the pane that both open side areas leave at 1440 px (about 640 px); a phone's width
    // takes a second row and never more than that.
    const rows = await rowsOf(tabs);
    if (width === 1440) expect(rows).toBe(1); else expect(rows).toBeLessThanOrEqual(2);
    await page.screenshot({ path: test.info().outputPath('topic-tabs.png') });
    // Every destination is reached by one press on its tab. Settings is a separate section page; the other six keep this list.
    for (const value of ['overview', 'threads', 'environments', 'documents', 'agents', 'activity'] as const) {
      const tab = list.locator(`[data-tab-value="${value}"]`);
      await tab.click();
      await expect(tab).toHaveAttribute('aria-selected', 'true');
      await expect.poll(() => new URL(page.url()).searchParams.get('tab') ?? 'overview').toBe(value);
      await allInList(list, tabs); expect(await rowsOf(tabs)).toBe(rows);
    }
    const activity = list.locator('[data-tab-value="activity"]');
    await page.reload(); await expect(activity).toHaveAttribute('aria-selected', 'true'); await allInList(list, tabs);
    await activity.focus(); await page.keyboard.press('Home'); await expect(tabs.first()).toBeFocused(); await expect(tabs.first()).toHaveAttribute('aria-selected', 'true');
    await page.keyboard.press('End');
    await expect.poll(() => new URL(page.url()).searchParams.get('tab')).toBe('settings');
    await expect(page.getByRole('heading', { name: caption('@settings.org.sectionNames.general', locale), exact: true })).toBeVisible();
    await page.goto(`/topic/${ACME.fixLogin}?tab=overview`);
    await expect(tabs).toHaveCount(7);
    await list.locator('[data-tab-value="settings"]').click();
    await expect.poll(() => new URL(page.url()).searchParams.get('tab')).toBe('settings');
    await expect(page.getByRole('heading', { name: caption('@settings.org.sectionNames.general', locale), exact: true })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  });
}
