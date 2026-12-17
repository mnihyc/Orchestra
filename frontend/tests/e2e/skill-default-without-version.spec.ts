/** A skill with no published version can be put in a default; the choice and the saved row say that threads take nothing until one is published. */
import { expect, test } from '@playwright/test';
import type { ResolvedSetting } from '../../src/generated/api-types.ts';
import { SETTINGS_REGISTRY } from '../../src/generated/settings-registry.ts';
import english from '../../src/i18n/en.json' with { type: 'json' };
import chinese from '../../src/i18n/zh-CN.json' with { type: 'json' };
import { ADA } from '../doubles/chat-rows';
import { extraResourceFixtures } from '../doubles/extra-resources';
import { ACME, expectAccessibleSettled, PEOPLE, scenario, signIn, supplyDefaults } from './support.ts';

const KEY = 'agents.skills';
const settingPath = `/api/v1/nodes/${ACME.research}/settings/${KEY}`;
const definition = SETTINGS_REGISTRY.find((def) => def.key === KEY);
if (definition === undefined) throw new Error('The registry has no skills setting');
const inherited: ResolvedSetting = { key: KEY, value: {}, own: null, writable: true, locked_by: null, source: { scope: 'default', node: null }, parts: [] };
const owned = { administers: false, participating: true, admin_only: [], permissions: ['skill.view', 'skill.use', 'skill.manage'], through: [{ kind: 'owner' as const }] };
const fixtures = extraResourceFixtures(ADA, () => owned);
const bare = { ...fixtures.skill, id: '0199d1a8-7f3c-7a1e-8b3a-1c2d3e4f5a98', name: 'meeting-notes', address: 'acme.meeting-notes', latest: null, versions: 0, origin: null };

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [1440, 400]) {
  test(`a skill with no published version says what it gives threads, in the choice and on the saved row (${locale}/${theme}/${width})`, async ({ page }, info) => {
    await scenario();
    await page.setViewportSize({ width, height: 860 });
    await page.emulateMedia({ colorScheme: theme });
    const words = locale === 'en' ? english : chinese;
    await signIn(page, PEOPLE.ada);
    if (locale === 'zh-CN') {
      await page.goto('/settings/interface');
      await page.getByRole('combobox', { name: 'Language', exact: true }).click();
      await page.getByRole('option', { name: '简体中文', exact: true }).click();
    }
    let current: ResolvedSetting = inherited;
    await page.route('**/api/v1/settings/registry', (route) => route.fulfill({ json: [definition] }));
    await page.route(`**/api/v1/nodes/${ACME.research}/settings`, (route) => route.fulfill({ json: [current] }));
    await supplyDefaults(page, ACME.research, { registry: () => [definition], settings: () => [current] });
    await page.route((url) => url.pathname === '/api/v1/skills', (route) => route.fulfill({ json: [bare, fixtures.skill] }));
    await page.route((url) => url.pathname === settingPath || url.pathname === `${settingPath}/reach`, async (route) => {
      const request = route.request();
      if (new URL(request.url()).pathname.endsWith('/reach')) { await route.fulfill({ json: { applies: { orgs: 0, projects: 0, topics: 0, threads: 0 }, overrides: { items: [], next_cursor: null }, applications: [] } }); return; }
      const body: unknown = request.postDataJSON();
      if (typeof body !== 'object' || body === null || !('value' in body)) throw new Error('The setting write has no value');
      current = { ...inherited, value: body.value, own: { value: body.value, locked: false, revision: 1 },
        source: { scope: 'org', node: { id: ACME.research, kind: 'org', name: 'Research', redacted: false } } };
      await route.fulfill({ json: current });
    });
    await page.goto('/org/acme.research/settings/defaults');
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    const row = page.locator(`[data-setting="${KEY}"]`);
    await row.scrollIntoViewIfNeeded();
    await row.getByRole('button', { name: words.settings.compact.editValue.replace('{{name}}', words.settingRegistry.agents.skills.title), exact: true }).click();
    // The choice: the skill without a version is offered, and says what it gives.
    await row.getByRole('combobox', { name: words.settings.skills.add, exact: true }).click();
    const option = page.getByRole('option', { name: /meeting-notes/ });
    await expect(option).toContainText(words.settings.skills.noPublishedVersion);
    await expect(page.getByRole('option', { name: /pdf-tools/ })).not.toContainText(words.settings.skills.noPublishedVersion);
    await option.click();
    await expect(row.getByRole('list').getByText(words.settings.skills.noPublishedVersion, { exact: true })).toBeVisible();
    const choice = info.outputPath(`skill-default-choice-${locale}-${theme}-${width}.png`);
    await row.screenshot({ path: choice, animations: 'disabled' });
    await info.attach(`skill-default-choice-${locale}-${theme}-${width}`, { path: choice, contentType: 'image/png' });
    // The saved row: the value is kept, and the line stands beside it.
    await row.getByRole('button', { name: words.common.save, exact: true }).click();
    const saved = row.getByRole('status').filter({ hasText: words.settings.compact.saved });
    await expect(saved).toBeVisible();
    await expect(row).toContainText(`meeting-notes${words.resourceFacts.separator}${words.settings.skills.noPublishedVersion}`);
    await expectAccessibleSettled(page);
    await expect.poll(() => page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    const shot = info.outputPath(`skill-default-saved-${locale}-${theme}-${width}.png`);
    await row.screenshot({ path: shot, animations: 'disabled' });
    await info.attach(`skill-default-saved-${locale}-${theme}-${width}`, { path: shot, contentType: 'image/png' });
  });
}
