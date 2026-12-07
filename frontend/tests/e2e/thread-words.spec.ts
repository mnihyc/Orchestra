/** The words of the thread head: Idle for a thread that waits for a message, and what stops a thread that cannot start. */
import { expect, test } from '@playwright/test';

import { ago, head, MAIN, open, shoot, startIdle } from './polish-support.ts';
import { display } from '../doubles/thread-display.ts';
import { emit } from './support.ts';

startIdle();

test('the thread head says Idle for a thread whose last turn ended and waits for a message, whether or not the turn was read', async ({ page }) => {
  await open(page);
  const finished = display('finished', { finished_at: ago(60_000) });
  await emit(MAIN, { thread: { state: 'idle', display: finished } });
  await expect(head(page).getByText('Idle', { exact: true })).toBeVisible();
  await expect(head(page).getByText('Finished')).toHaveCount(0);
  await shoot(page, 'words-idle');
});

test('the thread head says what stops a thread that cannot start, in the words of its card', async ({ page }) => {
  await open(page);
  await emit(MAIN, { thread: { state: 'blocked', blocked: { reason: 'provider_exhausted', detail: null }, display: display('blocked', { blocked_reason: 'provider_exhausted' }) } });
  await expect(head(page).getByText('Blocked · provider limit reached', { exact: true })).toBeVisible();
  // The head stays one row: nothing of it wraps or runs out of the page.
  const box = await head(page).boundingBox();
  expect(box!.height).toBeLessThan(48);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
  await shoot(page, 'words-blocked');
});
