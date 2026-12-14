/** Composer guidance and the active phone sheet follow the same click path in both authored languages. */
import { expect, test } from '@playwright/test';
import { openLayoutRoute, prepareLayoutRoute, resourceFixtures, signInScreenRoute } from '../../e2e/layout-fixtures.ts';
import { caption } from '../../e2e/capture/open.ts';
import { ACME, scenario } from './support.ts';

for (const width of [400, 1440] as const) for (const theme of ['light', 'dark'] as const) for (const locale of ['en', 'zh-CN'] as const) {
  test(`composer guidance and covered Parameters controls ${width}/${theme}/${locale}`, async ({ page }, info) => {
    await scenario(); await resourceFixtures(page);
    await signInScreenRoute(page, { width, theme, locale });
    await page.reload();
    const words = (key: string) => caption(`@${key}`, locale);
    const row = { pattern: '/thread/$threadId', url: `/thread/${ACME.mainThread}`, fixture: 'background-running' } as const;
    await prepareLayoutRoute(page, row); await page.goto(row.url);
    const controls = page.locator('[data-composer-controls]'); await expect(controls).toBeVisible();
    const helps = page.locator('[data-help-article="paste-and-upload"][data-help-heading="message-files"]:visible');
    await info.attach('attachment-help', { body: JSON.stringify(await helps.evaluateAll((items) => items.map((item) => ({ name: item.getAttribute('aria-label'), parent: item.parentElement?.outerHTML })))), contentType: 'application/json' });
    if (width === 400) {
      // A phone's row has no question mark: the same help is the last entry of the plus menu.
      await expect(helps).toHaveCount(0);
      await controls.getByRole('button', { name: words('composer.plus.label'), exact: true }).click();
      await page.getByRole('menuitem', { name: words('composer.plus.help'), exact: true }).click();
      await expect(page).toHaveURL(/\/help\/paste-and-upload/u);
      await page.goBack(); await expect(controls).toBeVisible();
    } else {
      await expect(helps).toHaveCount(1);
      await helps.click(); await expect(page.getByRole('dialog', { name: words('uploadHelp.messageTitle'), exact: true })).toBeVisible(); await page.keyboard.press('Escape');
    }
    // openLayoutRoute names the controls in the document's language, read when it is called: the document starts in the device's
    // language and takes the person's once their settings are read, so it is called only when the person's language is in place.
    const inLanguage = () => expect(page.locator('html')).toHaveAttribute('lang', locale);
    const parameters = { ...row, fixture: 'thread-options-allowed' } as const;
    await prepareLayoutRoute(page, parameters); await page.reload(); await inLanguage(); await openLayoutRoute(page, parameters);
    await expect(page.getByTestId('parameters-panel')).toBeVisible();
    if (width === 400) {
      await expect(page.locator('[data-mobile-main-tabs]')).toHaveAttribute('inert', '');
      await expect(page.locator('[data-mobile-main-tabs]')).toHaveCSS('visibility', 'hidden');
      await page.getByRole('button', { name: words('common.close'), exact: true }).click();
      await expect(page.locator('[data-mobile-main-tabs]')).not.toHaveAttribute('inert', '');
      await expect(page.locator('[data-mobile-main-tabs]')).toHaveCSS('visibility', 'visible');
    }
    const sharing = { ...row, fixture: 'agent-share-ladders' } as const;
    await prepareLayoutRoute(page, sharing); await page.goto(sharing.url); await inLanguage(); await openLayoutRoute(page, sharing);
    await expect(page.locator('[data-help-article="paste-and-upload"][data-help-heading="message-files"]:visible')).toHaveCount(0);
    await page.getByRole('combobox', { name: words('access.agents.dialog.whose'), exact: true }).click();
    await expect(page.getByRole('listbox', { name: words('access.agents.dialog.whose'), exact: true })).toContainText(words('ui.combobox.minimumQuery_other').replace('{{count}}', '2'));
  });
}
