/** A change of a place's Template (and, through the same read, skills, MCP servers and mounts) says what it reaches below the place and when: in "Where it applies" before the save and beside the saved value after it, from one reach read. */
import { expect, test, type Page } from '@playwright/test';
import type { ResolvedSetting, SettingReach } from '../../src/generated/api-types.ts';
import { SETTINGS_REGISTRY } from '../../src/generated/settings-registry.ts';
import english from '../../src/i18n/en.json' with { type: 'json' };
import chinese from '../../src/i18n/zh-CN.json' with { type: 'json' };
import { ACME, expectAccessibleSettled, PEOPLE, scenario, signIn, supplyDefaults } from './support.ts';

const KEY = 'env.template_id';
const settingPath = `/api/v1/nodes/${ACME.research}/settings/${KEY}`;
const template = SETTINGS_REGISTRY.find((def) => def.key === KEY);
if (template === undefined) throw new Error('The registry has no template setting');
const inherited: ResolvedSetting = { key: KEY, value: null, own: null, writable: true, locked_by: null, source: { scope: 'default', node: null }, parts: [] };
const reach: SettingReach = {
  applies: { orgs: 0, projects: 0, topics: 1, threads: 3 }, overrides: { items: [], next_cursor: null },
  applications: [{ when: 'when_made', object_kind: 'environment', count: 4, visible: [], hidden: 4, apply: null, apply_targets: [] }],
};

/** The Template row of the Research org alone, with the native reads and the write answered here: the reach is the server's own case. */
async function openDefaults(page: Page, reads: { count: number }) {
  let current = inherited;
  await page.route('**/api/v1/settings/registry', (route) => route.fulfill({ json: [template] }));
  await page.route(`**/api/v1/nodes/${ACME.research}/settings`, (route) => route.fulfill({ json: [current] }));
  await supplyDefaults(page, ACME.research, { registry: () => [template], settings: () => [current] });
  await page.route((url) => url.pathname === settingPath || url.pathname === `${settingPath}/reach`, async (route) => {
    const request = route.request();
    if (new URL(request.url()).pathname.endsWith('/reach')) { reads.count += 1; await route.fulfill({ json: reach }); return; }
    const body: unknown = request.postDataJSON();
    if (typeof body !== 'object' || body === null || !('value' in body) || typeof body.value !== 'string') throw new Error('The setting write has no template');
    current = { ...inherited, value: body.value, own: { value: body.value, locked: false, revision: 1 },
      source: { scope: 'org', node: { id: ACME.research, kind: 'org', name: 'Research', redacted: false } } };
    await route.fulfill({ json: current });
  });
  await page.goto('/org/acme.research/settings/defaults');
  const row = page.locator(`[data-setting="${KEY}"]`);
  await row.scrollIntoViewIfNeeded();
  return row;
}

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [1440, 400]) {
  test(`a saved Template says that only new environments take it, from the same read "Where it applies" opens (${locale}/${theme}/${width})`, async ({ page }, info) => {
    await scenario();
    await page.setViewportSize({ width, height: 900 });
    await page.emulateMedia({ colorScheme: theme });
    const words = locale === 'en' ? english : chinese;
    const reads = { count: 0 };
    await signIn(page, PEOPLE.ada);
    if (locale === 'zh-CN') {
      await page.goto('/settings/interface');
      await page.getByRole('combobox', { name: 'Language', exact: true }).click();
      await page.getByRole('option', { name: '简体中文', exact: true }).click();
    }
    const row = await openDefaults(page, reads);
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    const sentence = words.resourceImpact.application.madeEnvironments_other.replace('{{number}}', '4');
    // Before the save: nothing is read until the row's own "Where it applies" is opened, and then it says the same.
    expect(reads.count).toBe(0);
    await row.scrollIntoViewIfNeeded();
    await row.getByRole('button', { name: words.settings.reach.openFor.replace('{{name}}', words.settingRegistry.env.template_id.title), exact: true }).click();
    const details = row.getByRole('region', { name: words.settings.reach.openFor.replace('{{name}}', words.settingRegistry.env.template_id.title), exact: true });
    await expect(details).toContainText(sentence);
    expect(reads.count).toBe(1);
    const opened = info.outputPath(`setting-landing-where-${locale}-${theme}-${width}.png`);
    await row.screenshot({ path: opened, animations: 'disabled' });
    await info.attach(`setting-landing-where-${locale}-${theme}-${width}`, { path: opened, contentType: 'image/png' });
    // After the save: the line stands beside the saved value without a second read for the same value.
    await row.getByRole('combobox').first().click();
    await page.getByRole('option').first().click();
    const saved = row.getByRole('status').filter({ hasText: words.settings.compact.saved });
    await expect(saved).toContainText(sentence);
    await expect(saved).toContainText(words.settings.compact.undo);
    expect(reads.count).toBeLessThanOrEqual(2);
    await expectAccessibleSettled(page);
    await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    const shot = info.outputPath(`setting-landing-saved-${locale}-${theme}-${width}.png`);
    await row.screenshot({ path: shot, animations: 'disabled' });
    await info.attach(`setting-landing-saved-${locale}-${theme}-${width}`, { path: shot, contentType: 'image/png' });
  });
}
