/** Usable topic profiles and qualified settings sections in both languages, widths and themes. */
import { expect, test } from '@playwright/test';
import { RUNS_ON } from '../doubles/fixtures.ts';
import { ACME, expectAccessible, openTopicTab, scenario, signIn } from './support.ts';

const DOUBLE = `http://127.0.0.1:${process.env.ORCH_DOUBLE_PORT ?? '31871'}`;
const CONTROL_TIMEOUT_MS = 10_000;
test.beforeEach(async () => { await scenario(); });

for (const locale of ['en', 'zh-CN'] as const) {
  test(`Agents lists real usable profiles and settings tabs name their section and place (${locale})`, async ({ page }) => {
    await signIn(page);
    const appearance = await fetch(`${DOUBLE}/__double/first-steps/appearance`, { method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ locale, theme: 'system' }), signal: AbortSignal.timeout(CONTROL_TIMEOUT_MS) });
    expect(appearance.ok).toBe(true);
    const reads: string[] = []; const writes: string[] = [];
    page.on('request', (request) => {
      const path = new URL(request.url()).pathname;
      if (request.method() === 'GET') reads.push(path);
      else writes.push(path);
    });
    await page.goto(`/topic/${ACME.fixLogin}?tab=activity`);
    const main = page.getByRole('main');
    await expect(main.getByRole('heading', { name: 'Fix login', level: 1, exact: true })).toBeVisible();
    expect(reads.filter((path) => path.endsWith('/binding/options'))).toEqual([]);
    const optionsReply = page.waitForResponse((response) => response.request().method() === 'GET' && new URL(response.url()).pathname.endsWith(`/nodes/${ACME.fixLogin}/binding/options`));
    await openTopicTab(page, locale === 'en' ? 'Agents' : '智能体');
    expect((await optionsReply).ok()).toBe(true);
    const panel = main.locator('[data-topic-agents]');
    await expect(panel).toBeVisible();
    const codex = panel.getByRole('link', { name: 'Codex', exact: true });
    await expect(codex).toHaveCount(1);
    await expect(codex).toHaveAttribute('href', `/resources/agents/${RUNS_ON.codex}`);
    await expect(panel.getByRole('link', { name: 'Claude Code', exact: true })).toHaveCount(0);
    await expect(panel.getByText(locale === 'en' ? 'Default agent' : '默认智能体', { exact: true })).toHaveCount(1);
    await expect(panel.getByText(locale === 'en' ? 'Default provider' : '默认提供方', { exact: true })).toHaveCount(1);
    await expect(panel.getByRole('link', { name: 'OpenAI key', exact: true })).toHaveAttribute('href', `/resources/providers/${RUNS_ON.openAiKey}`);
    await expect(panel.getByText('GPT-5.4', { exact: true })).toBeVisible();
    await expect(panel).not.toContainText('harness_unreported');
    await expect(panel).not.toContainText('gpt-5.4');
    expect(reads.filter((path) => path.endsWith('/binding/options'))).toHaveLength(1);
    expect(reads.filter((path) => path.includes('/agent-shares'))).toEqual([]);
    expect(writes.filter((path) => path.includes('/settings/agent.'))).toEqual([]);

    for (const width of [1440, 400]) for (const theme of ['light', 'dark'] as const) {
      await page.setViewportSize({ width, height: 900 });
      await expectAccessible(page, theme, '[data-topic-agents]');
      const geometry = await panel.evaluate((element) => {
        const box = element.getBoundingClientRect();
        return { fits: box.right <= window.innerWidth && element.scrollWidth <= element.clientWidth + 1,
          offsets: Array.from(element.querySelectorAll('li')).flatMap((row) => {
            const icon = row.querySelector('svg')?.getBoundingClientRect(); const link = row.querySelector('a')?.getBoundingClientRect();
            return icon === undefined || link === undefined ? [] : [Math.abs(icon.top + icon.height / 2 - link.top - 12)];
          }) };
      });
      expect(geometry.fits).toBe(true);
      for (const offset of geometry.offsets) expect(offset).toBeLessThan(1);
      await page.screenshot({ path: test.info().outputPath(`topic-agents-${locale}-${width}-${theme}.png`), fullPage: true });
    }

    const defaults = panel.getByRole('link', { name: locale === 'en' ? 'Defaults' : '默认设置', exact: true });
    await defaults.focus(); await page.keyboard.press('Enter');
    const defaultsName = locale === 'en' ? 'Defaults' : '默认设置';
    const generalName = locale === 'en' ? 'General' : '常规';
    const tabs = page.getByRole('tablist', { name: locale === 'en' ? 'Main area' : '主区域', exact: true });
    await expect(page).toHaveURL((url) => url.pathname === `/topic/${ACME.fixLogin}` && url.searchParams.get('tab') === 'settings' && url.searchParams.get('section') === 'defaults');
    await expect(tabs.getByRole('tab', { name: `${defaultsName} · Fix login`, exact: true })).toHaveCount(1);
    await expect(main.getByRole('heading', { level: 1, name: defaultsName, exact: true })).toBeVisible();
    const navigation = main.getByRole('navigation', { name: locale === 'en' ? 'Sections of the settings of Fix login' : 'Fix login设置的各个部分', exact: true });
    // At this width (400 px, where the loop above left the page) the sections are one strip of links, each in view (88884c2edd).
    const general = navigation.getByRole('link', { name: generalName, exact: true });
    await expect(general).toBeVisible();
    await expect(navigation.getByRole('combobox')).toHaveCount(0);
    await general.click();
    const heading = main.getByRole('heading', { level: 1, name: generalName, exact: true });
    await expect(heading).toBeVisible();
    await expect(page).toHaveURL((url) => url.pathname === `/topic/${ACME.fixLogin}` && url.searchParams.get('tab') === 'settings' && !url.searchParams.has('section'));
    await expect(tabs.getByRole('tab', { name: `${generalName} · Fix login`, exact: true })).toHaveCount(1);
    await expect(page.getByRole('tab', { name: generalName, exact: true })).toHaveCount(0);
    const path = page.locator('[data-screen-path]:visible');
    const topicLink = path.getByRole('link', { name: 'Fix login', exact: true });
    await expect(topicLink).toHaveAttribute('href', `/topic/${ACME.fixLogin}?tab=overview`);
    await expect(path.locator('li').last()).toContainText('Fix login');
    await expect(path.getByText(locale === 'en' ? 'Settings' : '设置', { exact: true })).toHaveCount(0);
    for (const width of [1440, 400]) for (const theme of ['light', 'dark'] as const) {
      await page.setViewportSize({ width, height: 900 });
      await expectAccessible(page, theme, '[data-settings-frame]');
      await page.screenshot({ path: test.info().outputPath(`topic-settings-${locale}-${width}-${theme}.png`), fullPage: true });
    }
    await topicLink.focus(); await page.keyboard.press('Enter');
    await expect(main.getByRole('tab', { name: locale === 'en' ? 'Overview' : '概览', exact: true })).toHaveAttribute('aria-selected', 'true');
    await expect(page).toHaveURL(new RegExp(`/topic/${ACME.fixLogin}\\?tab=overview`));
  });
}

test('an address that names the first section of Settings opens the same screen, is written without it and adds no history entry', async ({ page }) => {
  await signIn(page);
  const main = page.getByRole('main');
  const general = main.getByRole('heading', { level: 1, name: 'General', exact: true });
  for (const [bare, named] of [
    [`/topic/${ACME.fixLogin}?tab=settings`, `/topic/${ACME.fixLogin}?tab=settings&section=general`],
    [`/project/${ACME.web}/settings`, `/project/${ACME.web}/settings?section=general`],
  ] as const) {
    await page.goto(bare);
    await expect(general).toBeVisible();
    await expect(page).toHaveURL((url) => `${url.pathname}${url.search}` === bare);
    const before = await page.evaluate(() => history.length);
    await page.goto(named);
    await expect(general).toBeVisible();
    await expect(page).toHaveURL((url) => `${url.pathname}${url.search}` === bare);
    // The open itself is the one entry; the rewrite to the address without the section replaced it.
    expect(await page.evaluate(() => history.length)).toBe(before + 1);
  }
});
