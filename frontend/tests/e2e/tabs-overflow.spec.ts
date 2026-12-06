/** A topic's tabs stay on one row with the rest under More; section links keep their own complete navigation. */
import { expect, type Locator, test } from '@playwright/test';

import { ACME, scenario, signIn } from './support.ts';

async function expectVisibleControls(strip: Locator, controls: Locator) {
  const box = await strip.boundingBox();
  expect(box).not.toBeNull();
  if (box === null) return;
  for (const control of await controls.all()) {
    await expect(control).toBeVisible();
    const bounds = await control.boundingBox();
    expect(bounds).not.toBeNull();
    if (bounds === null) continue;
    // One CSS pixel allows rounding of fractional borders at different device scales.
    expect(bounds.x).toBeGreaterThanOrEqual(box.x - 1);
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(box.x + box.width + 1);
    expect(bounds.y).toBeGreaterThanOrEqual(box.y - 1);
    expect(bounds.y + bounds.height).toBeLessThanOrEqual(box.y + box.height + 1);
  }
  expect(await strip.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true);
  await expect(strip.getByRole('button', { name: /More|tabs out of view/ })).toHaveCount(0);
}

/** Where the room is narrow, a settings page's sections are one strip that scrolls sideways, never a dropdown (52b99743c9,
 * 88884c2edd): the names share one line, nothing is folded away, and each name comes wholly into the strip's view when the
 * keyboard reaches it. */
async function expectReachableStrip(strip: Locator, controls: Locator) {
  const box = await strip.boundingBox();
  expect(box).not.toBeNull();
  if (box === null) return;
  const tops = await controls.evaluateAll((items) => items.map((item) => item.getBoundingClientRect().top));
  expect(Math.max(...tops) - Math.min(...tops)).toBeLessThan(1);
  for (const control of await controls.all()) {
    await control.focus();
    await expect(control).toBeVisible();
    const bounds = await control.boundingBox();
    expect(bounds).not.toBeNull();
    if (bounds === null) continue;
    // One CSS pixel allows rounding of fractional borders at different device scales.
    expect(bounds.x).toBeGreaterThanOrEqual(box.x - 1);
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(box.x + box.width + 1);
    expect(bounds.y).toBeGreaterThanOrEqual(box.y - 1);
    expect(bounds.y + bounds.height).toBeLessThanOrEqual(box.y + box.height + 1);
  }
  await expect(strip.getByRole('button', { name: /More|tabs out of view/ })).toHaveCount(0);
}

test.beforeEach(async () => { await scenario(); });

for (const width of [400, 768]) {
  test(`all topic tabs stay on one row and are reachable by pointer and keyboard at ${width}px`, async ({ page }) => {
    await signIn(page);
    await page.setViewportSize({ width, height: 900 });
    await page.goto(`/topic/${ACME.fixLogin}`);
    const strip = page.locator('[data-navigation-strip="tabs"]').first();
    const tabs = strip.getByRole('tab'), every = strip.getByRole('tab', { includeHidden: true });
    await expect(every).toHaveCount(7);
    const list = strip.getByRole('tablist');
    // One row that fits its strip: the tabs in view share a line, those that do not fit wait under More at its end.
    const positions = await tabs.evaluateAll((items) => items.map((item) => item.getBoundingClientRect().top));
    expect(Math.max(...positions) - Math.min(...positions)).toBeLessThan(1);
    expect(await list.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true);
    // Every tab but Settings by pointer, from the row or from More; the chosen one joins the row.
    for (const [value, name] of [['overview', 'Overview'], ['threads', 'Threads'], ['environments', 'Environments'], ['documents', 'Documents'], ['agents', 'Agents'], ['activity', 'Activity']] as const) {
      const tab = strip.locator(`[role="tab"][data-tab-value="${value}"]`);
      if (await tab.isVisible()) await tab.click();
      else { await strip.getByRole('button', { name: 'More', exact: true }).click(); await page.getByRole('menuitemradio', { name: new RegExp(`^${name}`, 'u') }).click(); }
      await expect(tab).toHaveAttribute('aria-selected', 'true'); await expect(tab).toBeVisible();
    }
    await strip.locator('[role="tab"][data-tab-value="activity"]').press('Home');
    await expect(tabs.first()).toHaveAttribute('aria-selected', 'true');
    await expect(tabs.first()).toBeFocused();
    const visible = await tabs.first().boundingBox(), viewport = await list.boundingBox();
    expect(visible).not.toBeNull(); expect(viewport).not.toBeNull();
    if (visible !== null && viewport !== null) {
      expect(visible.x).toBeGreaterThanOrEqual(viewport.x - 1);
      expect(visible.x + visible.width).toBeLessThanOrEqual(viewport.x + viewport.width + 1);
    }
    // End includes Settings, which opens its own section page and replaces this list.
    await tabs.first().press('End');
    await expect.poll(() => new URL(page.url()).searchParams.get('tab')).toBe('settings');
    await expect(page.getByRole('heading', { name: 'General', exact: true })).toBeVisible();
    await page.goto(`/topic/${ACME.fixLogin}?tab=overview`);
    await expect(every).toHaveCount(7);
    const settings = strip.locator('[role="tab"][data-tab-value="settings"]');
    if (await settings.isVisible()) await settings.click();
    else { await strip.getByRole('button', { name: 'More', exact: true }).click(); await page.getByRole('menuitemradio', { name: 'Settings', exact: true }).click(); }
    await expect.poll(() => new URL(page.url()).searchParams.get('tab')).toBe('settings');
    await expect(page.getByRole('heading', { name: 'General', exact: true })).toBeVisible();
  });

  test(`all settings and resource destinations remain reachable at ${width}px`, async ({ page }) => {
    await signIn(page);
    await page.setViewportSize({ width, height: 900 });
    const scenes = [
      { path: '/org/acme/settings/general', label: 'Sections of the settings of Acme', count: 11, resources: false },
      // Ten kinds since Pools joined the resources (f5fb1e71a4, e9200228f0).
      { path: '/resources/providers', label: 'Kinds of resources', count: 10, resources: true },
      { path: '/settings/profile', label: 'Your settings', count: 10, resources: false },
    ];
    for (const { path, label, count, resources } of scenes) {
      await page.goto(path);
      const nav = page.getByRole('navigation', { name: label, exact: true });
      await expect(nav).toBeVisible();
      const strip = resources ? nav.locator('[data-navigation-strip="links"]') : nav;
      const links = strip.getByRole('link');
      const anchors = resources ? links : nav.locator('a[data-section-id]');
      await expect(anchors).toHaveCount(count);
      const destination = await anchors.last().getAttribute('href');
      if (destination === null) throw new Error('The last section must have a native destination');
      const chooser = nav.getByRole('combobox', { name: label, exact: true });
      const usesChooser = await chooser.isVisible();
      // A phone's settings sections are a sideways strip (expectReachableStrip); the kinds of resources keep their own strip.
      const sideways = !resources && width === 400;
      if (usesChooser) {
        // Narrow settings use a searchable chooser backed by the same scoped links.
        await expectVisibleControls(nav, chooser);
        await chooser.click();
        const options = page.getByRole('listbox', { name: label, exact: true }).getByRole('option');
        await expect(options).toHaveCount(count);
        await chooser.press('End');
        await expect(options.last()).toHaveAttribute('aria-selected', 'true');
        await expect(options.last()).toBeInViewport();
        await chooser.press('Home');
        await expect(options.first()).toHaveAttribute('aria-selected', 'true');
        await expect(options.first()).toBeInViewport();
        await options.last().click();
      } else {
        await expect(links).toHaveCount(count);
        if (sideways) await expectReachableStrip(strip, links); else await expectVisibleControls(strip, links);
        await links.first().focus();
        if (resources) {
          await links.first().press('End');
          await expect(links.last()).toBeFocused();
          await links.last().press('Home');
          await expect(links.first()).toBeFocused();
        } else {
          for (let index = 1; index < count; index++) await page.keyboard.press('Tab');
          await expect(links.last()).toBeFocused();
        }
        await links.last().click();
      }
      await expect.poll(() => new URL(page.url()).pathname).toBe(new URL(destination, page.url()).pathname);
      const controls = usesChooser ? chooser : links;
      await expect(controls).toHaveCount(usesChooser ? 1 : count);
      if (sideways && !usesChooser) await expectReachableStrip(strip, controls); else await expectVisibleControls(strip, controls);
    }
  });
}
