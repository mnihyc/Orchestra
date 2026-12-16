/** The existing placement menu, directory browser and frozen native plan are one click path. */
import { expect, test } from '@playwright/test';
import { caption } from '../../e2e/capture/open.ts';
import { signInScreenRoute } from '../../e2e/layout-fixtures.ts';
import { change, MAIN } from './change-support.ts';
import { bodySent, emit, replySent, scenario } from './support.ts';

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [400, 1440] as const) {
  test(`selects a machine-relative directory through its saved native switch plan ${locale}/${theme}/${width}`, async ({ page }, info) => {
    await scenario(); await change.mode('manual'); await emit(MAIN, { thread: { state: 'idle' } });
    await signInScreenRoute(page, { width, theme, locale }); await page.goto(`/thread/${MAIN}`);
    await page.locator('[data-thread-more]').click();
    await page.getByRole('menuitem', { name: caption('@thread.header.placement', locale), exact: true }).hover();
    await page.getByRole('menuitem', { name: caption('@change.menu.move', locale), exact: true }).click();
    // Moving a thread opens its location field with the list of where it runs open; the directory is chosen in the list's foot and
    // reviewed from there, which opens the switch dialog with its saved native plan.
    const where = page.getByRole('dialog', { name: caption('@start.where.title', locale), exact: true });
    await where.getByRole('button', { name: caption('@change.directory.change', locale), exact: true }).click();
    await where.getByRole('button', { name: caption('@change.directory.browse', locale), exact: true }).click();
    const picker = page.getByRole('dialog', { name: caption('@change.directory.browse', locale), exact: true });
    await picker.getByRole('button', { name: 'web', exact: true }).click();
    await picker.getByRole('button', { name: 'src', exact: true }).click();
    await expect(picker.getByTitle('web/src', { exact: true })).toBeVisible();
    await picker.getByRole('button', { name: caption('@change.directory.use', locale), exact: true }).click();
    const planResponse = page.waitForResponse(async (response) => {
      if (!response.url().endsWith(`/threads/${MAIN}/forks/preflight`)) return false;
      const body: unknown = await bodySent(response.request());
      return typeof body === 'object' && body !== null && 'directory' in body && body.directory === 'web/src';
    });
    await where.getByRole('button', { name: caption('@start.where.review', locale), exact: true }).click();
    const form = page.getByRole('dialog', { name: caption('@change.title.switch', locale).replace('{{name}}', 'Main thread'), exact: true });
    const plan: unknown = await replySent(await planResponse);
    if (typeof plan !== 'object' || plan === null || !('preflight_id' in plan) || typeof plan.preflight_id !== 'string') throw new Error('The native saved plan is required');
    await expect(form.locator('[data-plan]')).toContainText(caption('@change.directory.planned', locale).replace('{{path}}', 'web/src'));
    await page.screenshot({ path: info.outputPath('switch-directory-plan.png') });
    const submitted = page.waitForRequest((request) => request.method() === 'POST' && request.url().endsWith(`/threads/${MAIN}/forks`));
    await form.getByRole('button', { name: caption('@change.confirm.switch', locale), exact: true }).click();
    expect(await bodySent(await submitted)).toEqual({ preflight_id: plan.preflight_id });
    await change.finish();
    await expect(form.getByRole('button', { name: caption('@change.result.doneButton', locale), exact: true })).toBeVisible();
  });
}
