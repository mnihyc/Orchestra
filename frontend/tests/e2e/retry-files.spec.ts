/** Retrying a turn that changed files says what becomes of them: "keep the files", or "restore the files first". */
import { expect, test } from '@playwright/test';
import { language } from './ask-support';
import { turn } from '../doubles/thread-rows';
import { ACME, DOUBLE, playScene, scenario } from './support';

const SHOTS = process.env.PT_SHOTS;

for (const [name, permissions, entries] of [
  ['may restore', ['files.view', 'files.manage'], 2],
  ['may not restore', ['files.view'], 1],
] as const) test(`Retry of a turn that changed files offers ${entries} choice(s) when the person ${name}`, async ({ page, request }) => {
  await scenario(); await playScene(ACME.mainThread, 'history');
  const at = '2026-10-01T10:15:00.000Z';
  expect((await request.post(`${DOUBLE}/__double/thread/emit`, { data: { thread: ACME.mainThread, rows: {
    thread: { environment_permissions: [...permissions] },
    turns: [{ ...turn('t2', { ordinal: 2, state: 'completed', inputId: 'in-2', startedAt: '2026-10-01T10:10:00.000Z', completedAt: at, tokens: 41_900 }), before_snapshot_id: 'snap-before-t2' }],
  } } })).ok()).toBe(true);
  const t = await language(page, request, 'en', 'light');
  for (const [width, height] of [[1440, 900], [400, 860]] as const) {
    await page.setViewportSize({ width, height });
    await page.goto(`/thread/${ACME.mainThread}`);
    const retry = page.getByRole('button', { name: t('timeline.footer.retry'), exact: true }).last();
    await expect(retry).toBeEnabled();
    if (entries === 1) {
      // One choice: Retry acts at once and says its files stay.
      await retry.hover();
      await expect(page.getByRole('tooltip')).toContainText(t('timeline.footer.filesStay'));
      await expect(page.getByRole('menu')).toHaveCount(0);
      if (SHOTS !== undefined) await page.screenshot({ path: `${SHOTS}/7-retry-one-choice-${width}.png` });
      continue;
    }
    await retry.click();
    const menu = page.getByRole('menu');
    await expect(menu.getByRole('menuitem')).toHaveCount(entries);
    await expect(menu.getByRole('menuitem').first()).toHaveText(t('timeline.footer.retryKeep'));
    await expect(menu.getByRole('menuitem').nth(1)).toHaveText(t('timeline.footer.retryRestore', { count: 1 }));
    await expect(page.getByRole('dialog')).toHaveCount(0);
    if (SHOTS !== undefined) await page.screenshot({ path: `${SHOTS}/7-retry-menu-${entries}-${width}.png` });
    await page.keyboard.press('Escape');
  }
});
