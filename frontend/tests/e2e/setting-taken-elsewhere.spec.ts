/** A place's mounts and MCP servers reach the environments homed there or below it; where its own threads run in environments homed above, "Where it applies" says where those take them from, with a link to that place's Defaults. */
import { expect, test, type Page } from '@playwright/test';
import type { ResolvedSetting, SettingReach } from '../../src/generated/api-types.ts';
import { SETTINGS_REGISTRY } from '../../src/generated/settings-registry.ts';
import english from '../../src/i18n/en.json' with { type: 'json' };
import chinese from '../../src/i18n/zh-CN.json' with { type: 'json' };
import { ACME, expectAccessibleSettled, PEOPLE, scenario, signIn, supplyDefaults } from './support.ts';

const reach: SettingReach = {
  applies: { orgs: 0, projects: 0, topics: 3, threads: 4 }, overrides: { items: [], next_cursor: null },
  applications: [{ when: 'updated', object_kind: 'environment', count: 1, visible: [], hidden: 1, apply: null, apply_targets: [] }],
  elsewhere: [{ from: { id: ACME.research, kind: 'org', name: 'Research', redacted: false, thread_display: null }, environments: 3 }],
};

/** The row of one setting at the Web project alone, with the native reads answered here: the reach is the server's own case. */
async function openDefaults(page: Page, key: string, reads: { count: number }, served: SettingReach = reach) {
  const def = SETTINGS_REGISTRY.find((one) => one.key === key);
  if (def === undefined) throw new Error(`The registry has no ${key}`);
  const current: ResolvedSetting = { key, value: null, own: null, writable: true, locked_by: null, source: { scope: 'default', node: null }, parts: [] };
  await page.route('**/api/v1/settings/registry', (route) => route.fulfill({ json: [def] }));
  await page.route(`**/api/v1/nodes/${ACME.web}/settings`, (route) => route.fulfill({ json: [current] }));
  await supplyDefaults(page, ACME.web, { registry: () => [def], settings: () => [current] });
  await page.route((url) => url.pathname === `/api/v1/nodes/${ACME.web}/settings/${key}/reach`, async (route) => { reads.count += 1; await route.fulfill({ json: served }); });
  await page.goto(`/project/${ACME.web}/settings?section=defaults&setting=${key}`);
  const row = page.locator(`[data-setting="${key}"]`);
  await row.scrollIntoViewIfNeeded();
  return { row, title: def.key };
}

for (const key of ['env.mounts', 'mcp.enabled'] as const) for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [1440, 400]) {
  test(`${key} says where the environments this place's threads run in take it from, with a link to that place's Defaults (${locale}/${theme}/${width})`, async ({ page }, info) => {
    await scenario();
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 860 });
    await page.emulateMedia({ colorScheme: theme });
    const words = locale === 'en' ? english : chinese;
    const reads = { count: 0 };
    await signIn(page, PEOPLE.ada);
    if (locale === 'zh-CN') {
      await page.goto('/settings/interface');
      await page.getByRole('combobox', { name: 'Language', exact: true }).click();
      await page.getByRole('option', { name: '简体中文', exact: true }).click();
    }
    const { row } = await openDefaults(page, key, reads);
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    expect(reads.count).toBe(0);
    const title = key === 'env.mounts' ? words.settingRegistry.env.mounts.title : words.settingRegistry.mcp.enabled.title;
    const name = words.settings.reach.openFor.replace('{{name}}', title);
    await row.getByRole('button', { name, exact: true }).click();
    const details = row.getByRole('region', { name, exact: true });
    const template = key === 'env.mounts' ? words.settings.reach.elsewhereMounts_other : words.settings.reach.elsewhereMcp_other;
    await expect(details).toContainText(template.replace('{{number}}', '3').replace('<place/>', 'Research'));
    expect(reads.count).toBe(1);
    // The reached count stays what the engine reaches; the sentence names the other place and links to its Defaults.
    const link = details.getByRole('link', { name: 'Research', exact: true });
    await expect(link).toBeVisible();
    await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    // Drawn in the theme asked for, before the accessibility audit goes through both themes.
    const shot = info.outputPath(`setting-elsewhere-${key}-${locale}-${theme}-${width}.png`);
    await row.screenshot({ path: shot, animations: 'disabled' });
    await info.attach(`setting-elsewhere-${key}-${locale}-${theme}-${width}`, { path: shot, contentType: 'image/png' });
    await expectAccessibleSettled(page);
    // The link opens that org's Defaults at the same setting (at a phone's width the address is asked for first, as for every source link).
    await link.click();
    await expect(page).toHaveURL(new RegExp(`/org/acme\\.research/settings/defaults\\?setting=${key.replace('.', '\\.')}`));
  });
}

/** The same where the home is a place the reader may not see: the sentence says so, and names and links nothing. */
const hidden: SettingReach = { ...reach, elsewhere: [{ from: { id: ACME.research, kind: 'org', name: null, redacted: true, thread_display: null }, environments: 1 }] };

for (const key of ['env.mounts', 'mcp.enabled'] as const) for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [1440, 400]) {
  test(`${key} says that the environments this place's threads run in take it from a place the reader cannot see, and not "Set above" (${locale}/${theme}/${width})`, async ({ page }, info) => {
    test.skip(key === 'mcp.enabled' && (theme === 'dark' || width === 400), 'the sentence is the same for MCP servers: one look at it');
    await scenario();
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 860 });
    await page.emulateMedia({ colorScheme: theme });
    const words = locale === 'en' ? english : chinese;
    await signIn(page, PEOPLE.ada);
    if (locale === 'zh-CN') {
      await page.goto('/settings/interface');
      await page.getByRole('combobox', { name: 'Language', exact: true }).click();
      await page.getByRole('option', { name: '简体中文', exact: true }).click();
    }
    const { row } = await openDefaults(page, key, { count: 0 }, hidden);
    const title = key === 'env.mounts' ? words.settingRegistry.env.mounts.title : words.settingRegistry.mcp.enabled.title;
    const name = words.settings.reach.openFor.replace('{{name}}', title);
    await row.getByRole('button', { name, exact: true }).click();
    const details = row.getByRole('region', { name, exact: true });
    const template = key === 'env.mounts' ? words.settings.reach.elsewhereMounts_one : words.settings.reach.elsewhereMcp_one;
    await expect(details).toContainText(template.replace('{{number}}', '1').replace('<place/>', words.access.place.hidden));
    await expect(details).not.toContainText(words.settings.compact.hiddenSource);
    await expect(details.getByRole('link')).toHaveCount(0);
    await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    const shot = info.outputPath(`setting-elsewhere-hidden-${key}-${locale}-${theme}-${width}.png`);
    await row.screenshot({ path: shot, animations: 'disabled' });
    await info.attach(`setting-elsewhere-hidden-${key}-${locale}-${theme}-${width}`, { path: shot, contentType: 'image/png' });
    await expectAccessibleSettled(page);
  });
}
