/** Set and reload a target's defaults through the existing scoped settings screen. */
import { expect, test } from '@playwright/test';
import english from '../../src/i18n/en.json' with { type: 'json' };
import chinese from '../../src/i18n/zh-CN.json' with { type: 'json' };
import { ACME, bodySent, scenario, signIn } from './support';

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [1440, 400]) {
  test(`summary target defaults survive a scoped save (${locale}/${theme}/${width})`, async ({ page }, info) => {
    await scenario(); await page.setViewportSize({ width, height: 900 }); await page.emulateMedia({ colorScheme: theme });
    await signIn(page);
    if (locale === 'zh-CN') {
      await page.goto('/settings/interface');
      await page.getByRole('combobox', { name: 'Language', exact: true }).click();
      await page.getByRole('option', { name: '简体中文', exact: true }).click();
    }
    const words = locale === 'en' ? english : chinese;
    const fields = words.summaryOptions.fields;
    const targets = words.settingsEditors.targets;
    await page.goto(`/topic/${ACME.fixLogin}?tab=settings&section=defaults&setting=summary.targets`);
    const row = page.locator('[data-setting="summary.targets"]');
    await expect(row).toContainText(words.settingRegistry.summary.targets.title);
    await row.locator('[data-setting-editor-trigger]').click();
    const here = row.getByRole('radio', { name: words.settings.compact.here, exact: true });
    if (await here.count()) await here.click();
    // One compact row for each target: a target's members are set once it is refreshed automatically, starting from the
    // registry's defaults (the document's refresh is on content changes).
    const document = row.locator('[data-summary-target="document"]');
    const automatic = document.getByRole('switch', { name: `${fields.document}: ${targets.automatic}`, exact: true });
    await expect(automatic).not.toBeChecked();
    await automatic.click();
    const changed = document.locator('[data-event="content_changed"]');
    await expect(changed).toHaveAttribute('aria-pressed', 'true');
    const output = document.getByRole('spinbutton', { name: targets.output_chars, exact: true });
    await output.fill('1200');
    const saved = page.waitForResponse((response) => response.request().method() === 'PUT' && new URL(response.url()).pathname === `/api/v1/nodes/${ACME.fixLogin}/settings/summary.targets`);
    await output.press('Control+Enter');
    const response = await saved;
    expect(response.status()).toBe(200);
    const body = await bodySent(response.request()) as { value: { document: unknown } };
    // Only what was changed is the entry's own: the events stay the registry's.
    expect(body.value.document).toEqual({ automatic: true, output_chars: 1200 });
    await page.reload();
    await row.locator('[data-setting-editor-trigger]').click();
    await expect(automatic).toBeChecked();
    await expect(changed).toHaveAttribute('aria-pressed', 'true');
    await expect(output).toHaveValue('1200');
    // Help and search results are no summary targets of a place: they have no row.
    for (const target of ['help', 'search_results']) await expect(row.locator(`[data-summary-target="${target}"]`)).toHaveCount(0);
    await info.attach('summary target defaults', { body: await row.screenshot(), contentType: 'image/png' });
  });
}


for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [1440, 400]) {
  test(`chat title and catch-up options remain independent (${locale}/${theme}/${width})`, async ({ page }, info) => {
    await scenario(); await page.setViewportSize({ width, height: 900 }); await page.emulateMedia({ colorScheme: theme });
    await signIn(page);
    if (locale === 'zh-CN') {
      await page.goto('/settings/interface');
      await page.getByRole('combobox', { name: 'Language', exact: true }).click();
      await page.getByRole('option', { name: '简体中文', exact: true }).click();
    }
    const words = locale === 'en' ? english : chinese;
    const fields = words.summaryOptions.fields;
    await page.goto(`/topic/${ACME.fixLogin}?tab=settings&section=defaults&setting=summary.targets`);
    const row = page.locator('[data-setting="summary.targets"]');
    await info.attach('summary targets before chat title', { body: await row.screenshot(), contentType: 'image/png' });
    await row.locator('[data-setting-editor-trigger]').click();
    const here = row.getByRole('radio', { name: words.settings.compact.here, exact: true });
    if (await here.count()) await here.click();
    // Each target is one row of its own with its own Automatic switch, events and numbers: the chat's catch-up and its title are set apart.
    const targets = words.settingsEditors.targets;
    const automatic = (target: string, name: string) => row.locator(`[data-summary-target="${target}"]`).getByRole('switch', { name: `${name}: ${targets.automatic}`, exact: true });
    const catchUp = row.locator('[data-summary-target="chat"]');
    const title = row.locator('[data-summary-target="chat_title"]');
    await automatic('chat', fields.chat).click();
    await expect(automatic('chat_title', fields.chat_title)).not.toBeChecked();
    await automatic('chat_title', fields.chat_title).click();
    // The title is refreshed when a message is posted, as the registry's default says; only what is changed becomes the entry's own.
    await expect(title.locator('[data-event="message_posted"]')).toHaveAttribute('aria-pressed', 'true');
    const output = title.getByRole('spinbutton', { name: targets.output_chars, exact: true });
    await output.fill('80');
    await info.attach('chat title options draft', { body: await row.screenshot(), contentType: 'image/png' });
    const saved = page.waitForResponse((response) => response.request().method() === 'PUT' && new URL(response.url()).pathname === `/api/v1/nodes/${ACME.fixLogin}/settings/summary.targets`);
    await output.press('Control+Enter');
    const response = await saved;
    expect(response.status()).toBe(200);
    expect(await bodySent(response.request())).toMatchObject({ value: { chat: { automatic: true }, chat_title: { automatic: true, output_chars: 80 } } });
    await page.reload(); await row.locator('[data-setting-editor-trigger]').click();
    await expect(title.getByRole('spinbutton', { name: targets.output_chars, exact: true })).toHaveValue('80');
    await expect(automatic('chat', fields.chat)).toBeChecked();
    await expect(catchUp).toHaveCount(1);
    await info.attach('chat title options after reload', { body: await row.screenshot(), contentType: 'image/png' });
  });
}


for (const width of [1440, 400]) {
  test(`summary targets use the settings row's width and show complete numbers at ${width}`, async ({ page }) => {
    await scenario(); await page.setViewportSize({ width, height: 900 }); await signIn(page);
    await page.goto(`/project/${ACME.web}/settings?section=defaults&setting=summary.targets`);
    const row = page.locator('[data-setting="summary.targets"]');
    await row.locator('[data-setting-editor-trigger]').click();
    const thread = row.locator('[data-summary-target="thread"]');
    await expect(thread.getByText('32,000', { exact: true })).toBeVisible();
    const here = row.getByRole('radio', { name: 'Here', exact: true });
    if (await here.count()) await here.click();
    await thread.getByRole('switch').click();
    const input = thread.getByRole('spinbutton', { name: english.settingsEditors.targets.context_tokens });
    await expect(input).toHaveAttribute('placeholder', '32,000');
    expect(await input.evaluate((el) => {
      if (!(el instanceof HTMLInputElement)) return false;
      const css = getComputedStyle(el);
      const ctx = document.createElement('canvas').getContext('2d')!;
      ctx.font = css.font;
      return el.clientWidth - parseFloat(css.paddingLeft) - parseFloat(css.paddingRight) >= ctx.measureText(el.placeholder).width;
    })).toBe(true);
    const bounds = await thread.boundingBox(), room = await row.boundingBox();
    expect(bounds!.width).toBeGreaterThan(room!.width * 0.8);
    expect(await row.evaluate((el) => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  });
}
