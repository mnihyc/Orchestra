/** An explicitly opened off Links view gives its native state and the existing configuration control. */
import { expect, test } from '@playwright/test';
import english from '../../src/i18n/en.json' with { type: 'json' };
import chinese from '../../src/i18n/zh-CN.json' with { type: 'json' };
import type { DocumentLinks, DocumentSync } from '../../src/generated/api-types';
import { DOCS } from './documents-support';
import { readsOneByOne, scenario, signIn } from './support';
import { showWorkbenchView } from './workbench-support';

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) {
  test(`off document links ${locale}/${theme}`, async ({ page }, info) => {
    await scenario(); await page.emulateMedia({ colorScheme: theme }); await signIn(page);
    if (locale === 'zh-CN') {
      await page.goto('/settings/interface');
      await page.getByRole('combobox', { name: /^(Language|语言)$/ }).click();
      await page.getByRole('option', { name: '简体中文', exact: true }).click();
    }
    const words = locale === 'en' ? english : chinese;
    const linksOff = page.getByText(words.implicitAvailability.linksOff, { exact: true });
    const editor = page.getByRole('textbox', { name: words.documents.page.body, exact: true });
    const showLinks = async () => {
      // A retained narrow Links sheet covers the editor on a fresh document opening.
      await expect.poll(async () => await linksOff.isVisible() || await editor.isVisible()).toBe(true);
      if (!await linksOff.isVisible()) await showWorkbenchView(page, 'Links');
      await expect(linksOff).toBeVisible();
    };
    let locked = false;
    const linkSettings = (): DocumentLinks => ({ shown: [], own: [], inherited: ['referenced_by'], locked, writable: !locked });
    // A document's address opens with its session and the reads this device saw it ask first in one request (fed6bdafc0):
    // the page asks each read by itself here, so that the routes below see the reads they change (4223c4ff75).
    await readsOneByOne(page);
    // The joined document opening seeds Links before its separate reader is needed.
    await page.route(`**/api/v1/documents/${DOCS.plan}/sync*`, async (route) => {
      const response = await route.fetch();
      const data = await response.json() as DocumentSync;
      data.document.link_settings = linkSettings();
      await route.fulfill({ response, json: data });
    });
    await page.route(`**/api/v1/documents/${DOCS.plan}/links`, async (route) => {
      if (route.request().method() !== 'GET') { await route.continue(); return; }
      await route.fulfill({ json: linkSettings() });
    });
    for (const width of [1280, 400]) {
      await page.setViewportSize({ width, height: 1000 });
      await page.goto(`/doc/${DOCS.plan}`);
      await showLinks();
      const configure = page.getByRole('button', { name: words.links.dialog.title, exact: true });
      if (!locked) {
        await configure.click();
        const dialog = page.getByRole('dialog', { name: words.links.dialog.title, exact: true });
        await expect(dialog.getByRole('checkbox')).toHaveCount(4);
        await dialog.getByRole('button', { name: words.common.cancel, exact: true }).click();
        locked = true;
        await page.reload();
        await showLinks();
      }
      await expect(configure).toHaveAttribute('aria-disabled', 'true');
      await expect(configure).toHaveAttribute('aria-description', words.links.dialog.locked);
      await info.attach(`document-links-availability-${locale}-${theme}-${width}`, { body: await page.screenshot(), contentType: 'image/png' });
    }
  });
}
