/** Every screen says the same about what a turn changed: the end of the turn, the header's button, the work line and the Changes view. */
import { expect, test } from '@playwright/test';

import { begin, MAIN, openThread, showView, workspace } from './inspector-support.ts';
import { ACME, emit, signIn } from './support.ts';
import { sceneChanges, sceneRows } from './turn-changes-scene.ts';

test.use({ viewport: { width: 1600, height: 1000 } });

test.beforeEach(async () => {
  await begin();
  await emit(MAIN, sceneRows());
  await workspace('/changes', sceneChanges(MAIN));
});

test('the same four files are counted for the first turn on its card, its work line and its Changes view, and the unobserved turn says the tools reported its one', async ({ page }) => {
  await openThread(page);
  const conversation = page.getByRole('log', { name: 'Conversation' });
  await expect(conversation.locator('[data-turn-changes="t1"]')).toHaveText(/^4 files changed/u);
  await expect(conversation.locator('[data-turn-changes="t2"]')).toHaveText(/^Changes reported by tools: 1 file/u);
  await expect(conversation.getByRole('button', { name: /^Worked.* · 4 files changed/u })).toBeVisible();
  await expect(conversation.getByRole('button', { name: /^Worked.* · 1 file reported by tools/u })).toBeVisible();
  // Review opens the turn's own list: the four files, two of them written by a command, the created file with its 22 lines.
  await conversation.locator('[data-turn-files="t1"]').getByRole('button', { name: 'Review' }).click();
  const panel = page.getByTestId('changes-panel');
  await expect(panel.getByTestId('change-row')).toHaveCount(4);
  await expect(panel.locator('[data-by-command]')).toHaveCount(2);
  await expect(panel.locator('[data-changes-count]')).toContainText('4 files changed');
  await expect(panel.getByTestId('change-row').filter({ hasText: 'slugify.js' })).toContainText('+22');
  await expect(panel.getByTestId('change-row').filter({ hasText: 'slugify.js' })).toContainText('−0');
  await panel.getByRole('button', { name: /^slugify\.js/u }).click();
  await expect(panel.getByRole('table', { name: /Difference in web\/slugify\.js/u })).toBeVisible();
  await expect(panel).not.toContainText('Nothing changed in the text');
  // A file only a command wrote opens as it is now.
  await panel.getByTestId('change-row').filter({ hasText: 'csvjoin.js' }).getByRole('button').first().click();
  await expect(page.getByRole('tab', { name: /csvjoin\.js/u })).toBeVisible();
});

test('the thread scope lists the union of the turns, and says it is only known in part where one turn was not observed', async ({ page }) => {
  await openThread(page);
  await showView(page, /^Changes/);
  const panel = page.getByTestId('changes-panel');
  await expect(panel.getByTestId('change-row')).toHaveCount(5);
  await expect(panel.locator('[data-changes-count]')).toContainText('Known changes: 5 files');
});

test('another thread of the same environment lists none of this thread’s files, edited or observed', async ({ page }) => {
  await signIn(page);
  await page.goto(`/thread/${ACME.idleThread}`);
  await showView(page, /^Changes/);
  const panel = page.getByTestId('changes-panel');
  await expect(panel).toBeVisible();
  await expect(panel.getByTestId('change-row')).toHaveCount(0);
});
