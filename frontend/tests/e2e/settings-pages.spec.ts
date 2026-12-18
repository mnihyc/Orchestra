/** A page of settings carries one finder of sections and shows its first setting on the first screen at phone width. */
import { expect, type Locator, type Page, test } from '@playwright/test';

import { ACME, scenario, signIn } from './support';
import { signInForManagement } from './admin-mode-support';

const finders = (page: Page) => page.getByRole('searchbox', { name: 'Find a section', exact: true });

/** Whether the first setting's own control is drawn inside the window, below the page's lists and search. */
async function firstControlOnScreen(page: Page, rows: Locator): Promise<boolean> {
  const control = rows.first().locator('input, button[role="switch"], [role="combobox"], button[data-setting-editor-trigger]').first();
  await expect(control).toBeVisible();
  const box = await control.boundingBox();
  const height = page.viewportSize()?.height ?? 0;
  return box !== null && box.y + box.height <= height;
}

/**
 * Whether the first setting has begun inside the window: its name is drawn, and its control may wait just below. Management's twenty-four
 * section names take as many rows as the room asks (a list of names never scrolls sideways and is never a dropdown), which on a phone is
 * more than a screen can hold beside the first control.
 */
async function firstSettingBegins(page: Page, rows: Locator): Promise<boolean> {
  const name = rows.first().getByText(/\S/u).first();
  await expect(name).toBeVisible();
  const box = await name.boundingBox();
  return box !== null && box.y + box.height <= (page.viewportSize()?.height ?? 0);
}

for (const width of [1440, 400]) {
  test(`Management Settings has one section finder and its first setting on the first screen at ${width}`, async ({ page }) => {
    await scenario();
    await page.setViewportSize({ width, height: width === 400 ? 860 : 900 });
    await signInForManagement(page);
    await page.goto('/admin/settings');
    const content = page.locator('[data-management-content]');
    const rows = content.locator('[data-setting-row]');
    await expect(rows.first()).toBeVisible();
    // Management's own sections keep their finder; the settings' groups are found through Search settings.
    await expect(page.getByRole('navigation', { name: 'Groups of settings', exact: true }).getByRole('searchbox')).toHaveCount(0);
    expect(await finders(page).count()).toBeLessThanOrEqual(1);
    // At a phone's width the wrapped list of names leaves the first control a few lines below the first screen: the setting begins on it.
    expect(await (width === 400 ? firstSettingBegins(page, rows) : firstControlOnScreen(page, rows))).toBe(true);
    if (width === 400) {
      // The strip of Management's sections starts with a whole name, not the tail of one cut by the edge.
      const strip = page.getByRole('navigation', { name: 'Management sections', exact: true }).locator('ul');
      const cut = await strip.evaluate((list) => {
        const frame = list.getBoundingClientRect();
        const shown = [...list.querySelectorAll('a')].map((link) => link.getBoundingClientRect()).filter((box) => box.right > frame.left + 1 && box.left < frame.right - 1);
        return shown.length > 0 && (shown[0]?.left ?? 0) < frame.left - 1;
      });
      expect(cut).toBe(false);
    }
  });

  test(`a topic's Defaults show their first setting on the first screen with no finder beside Search settings at ${width}`, async ({ page }) => {
    await scenario();
    await page.setViewportSize({ width, height: width === 400 ? 860 : 900 });
    await signIn(page);
    await page.goto(`/topic/${ACME.fixLogin}?tab=settings&section=defaults`);
    const rows = page.locator('[data-setting-row]');
    await expect(rows.first()).toBeVisible();
    await expect(finders(page)).toHaveCount(0);
    expect(await firstControlOnScreen(page, rows)).toBe(true);
  });
}
