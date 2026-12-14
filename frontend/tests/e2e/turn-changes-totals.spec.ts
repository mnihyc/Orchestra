/** What a thread changed reads the same live and after a reload, in the head, on the end card and on the tab. */
import { expect, test } from '@playwright/test';

import { agentMessage, change, fileChange, turn, userMessage } from '../doubles/thread-rows.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { begin, MAIN, openThread, workspace } from './inspector-support.ts';
import { emit } from './support.ts';

test.use({ viewport: { width: 1440, height: 900 } });
test.beforeEach(async () => { await begin(); });

const at = '2026-12-03T10:00:00Z';
const OBSERVED = ['web/a.ts', 'web/b.ts', 'web/c.ts', 'web/d.ts'];
const rows = () => [
  userMessage('u1', 'Build it', { author: ADA, turn: 't1', inputId: 'in-1', at }),
  fileChange('e1', { turn: 't1', at, changes: [change('web/a.ts', '@@ -0,0 +1 @@\n+a\n', { change: 'add' })] }),
  agentMessage('a1', 'Done.', { turn: 't1', at }),
];

test('the end card says the same words when the turn ends as after a reload, from the turn\'s own totals', async ({ page }) => {
  const running = turn('t1', { ordinal: 1, state: 'running', inputId: 'in-1', startedAt: at });
  await emit(MAIN, { items: rows(), turns: [running] });
  await workspace('/changes', { changes: [] });
  await openThread(page);
  // The turn ends with what the server observed and totalled: more than the one edit the page holds.
  await emit(MAIN, { turns: [{ ...turn('t1', { ordinal: 1, state: 'completed', inputId: 'in-1', startedAt: at, completedAt: at }), files_changed: 4, files_changed_paths: OBSERVED, files_changed_complete: true, files_added: 246, files_removed: 8 }] });
  const card = page.locator('[data-turn-changes="t1"]');
  await expect(card).toHaveText(/^4 files changed · Lines from tools: \+246 −8/u);
  const live = await card.textContent();
  await page.reload();
  await expect(page.locator('[data-turn-changes="t1"]')).toHaveText(live ?? '');
  // The head counts the thread, and stays at phone width.
  await expect(page.locator('[data-thread-header]').getByRole('button', { name: /^4 files changed · Lines from tools: \+246 −8/u })).toBeVisible();
  await page.setViewportSize({ width: 400, height: 860 });
  await expect(page.locator('[data-thread-header]').getByRole('button', { name: /^4 files changed/u })).toBeVisible();
});

test('a Changes tab is named by its thread, and by no turn while it shows the latest run', async ({ page }) => {
  await emit(MAIN, { items: rows(), turns: [{ ...turn('t1', { ordinal: 1, state: 'completed', inputId: 'in-1', startedAt: at, completedAt: at }), files_changed: 4, files_changed_paths: OBSERVED, files_changed_complete: true }] });
  await openThread(page);
  await page.locator('[data-turn-files="t1"]').getByRole('button', { name: 'Review' }).click();
  await expect(page.getByTestId('changes-panel')).toBeVisible();
  // The latest run is "This turn": the turn's number names the tab only where an older turn is chosen.
  await expect(page.getByRole('tab', { name: 'Changes · Main thread', exact: true })).toBeVisible();
  await expect(page.getByRole('tab', { name: /Turn 1/u })).toHaveCount(0);
  await expect(page.getByRole('tab', { name: /Changes · View/u })).toHaveCount(0);
});
