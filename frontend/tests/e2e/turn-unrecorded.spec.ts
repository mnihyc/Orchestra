/** A turn whose files nobody recorded says so, with its reason, on its end card and in Changes: never "no file changed". */
import { expect, test } from '@playwright/test';

import { agentMessage, turn, userMessage } from '../doubles/thread-rows.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { begin, MAIN, openThread, workspace } from './inspector-support.ts';
import { emit } from './support.ts';

test.beforeEach(async () => { await begin(); });

const at = '2026-12-03T10:00:00Z';
const unrecorded = () => ({ ...turn('t1', { ordinal: 1, state: 'completed', inputId: 'in-1', startedAt: at, completedAt: at }), files_changed_paths: null, files_changed_complete: false, recording_notice: 'recorded_over:250000' });

for (const size of [{ width: 1440, height: 900 }, { width: 400, height: 860 }])
  test(`says on the end card and in Changes that the changes were not recorded, and why, at ${size.width} px`, async ({ page }) => {
    await page.setViewportSize(size);
    await emit(MAIN, {
      items: [userMessage('u1', 'Write 2,000 files', { author: ADA, turn: 't1', inputId: 'in-1', at }), agentMessage('a1', 'Done.', { turn: 't1', at })],
      turns: [unrecorded()],
    });
    await workspace('/changes', { changes: [] });
    await openThread(page);
    const card = page.locator('[data-turn-unrecorded="t1"]');
    await expect(card).toContainText("This turn's changes were not recorded");
    await expect(card).toContainText('more than 250,000 files');
    await page.locator('[data-thread-header]').getByRole('button', { name: 'Changes' }).click();
    const panel = page.getByTestId('changes-panel');
    await expect(panel).toContainText('These changes were not recorded');
    await expect(panel).toContainText('more than 250,000 files');
    await expect(panel).not.toContainText('has changed no file yet');
  });
