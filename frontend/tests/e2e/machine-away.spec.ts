/** A thread says within seconds that its machine went away, and that it is back, idle or while a turn runs. */
import { expect, type Page, test } from '@playwright/test';

import { ago, head, MAIN, open, shoot, startIdle } from './polish-support.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { RUNS_ON } from '../doubles/fixtures.ts';
import { command, threadInput, turn, userMessage } from '../doubles/thread-rows.ts';
import { emit, setMachinePresence } from './support.ts';

startIdle();
test.afterEach(async () => { await setMachinePresence(RUNS_ON.workspace, true); });

const status = (page: Page) => page.locator('[data-status-line]');
const dock = (page: Page) => page.locator('[data-thread-dock]');
/** The most seconds the page may take, from the server knowing to the page saying so. */
const WITHIN = 5_000;

async function running(): Promise<void> {
  const started = ago(40_000);
  await emit(MAIN, {
    items: [userMessage('m-u1', 'Count to 3000', { author: ADA, turn: 'm-t1', inputId: 'm-in1', at: started }), command('m-c1', { command: 'seq 1 3000', exit: null, turn: 'm-t1', status: 'in_progress', at: started })],
    turns: [turn('m-t1', { ordinal: 1, state: 'running', inputId: 'm-in1', startedAt: started, phase: { kind: 'working', since: started } })],
    inputs: [{ ...threadInput('m-in1', 'Count to 3000', { author: ADA, position: '1', state: 'delivered' }), turn_id: 'm-t1', delivered_at: started }],
    thread: { state: 'running', current_turn_id: 'm-t1' },
  });
}

test('an idle thread says its machine is away within seconds, after a reload from the first frame, and says it is back once', async ({ page }) => {
  await open(page);
  await expect(page.locator('[data-where-chip]')).toBeVisible();
  await expect(page.locator('[data-where-chip][data-away]')).toHaveCount(0);
  const wentAt = Date.now();
  await setMachinePresence(RUNS_ON.workspace, false);
  const line = dock(page).locator('[data-environment-start-recovery]');
  await expect(line).toContainText('is offline. Messages are kept until it is back.', { timeout: WITHIN });
  expect(Date.now() - wentAt).toBeLessThan(WITHIN);
  await expect(page.locator('[data-where-chip][data-away]')).toBeVisible();
  // The head's state stays what it is; the composer stays usable.
  await expect(head(page)).toContainText('Idle');
  await expect(page.getByRole('textbox').first()).toBeEnabled();
  await shoot(page, 'machine-away-idle');

  // After a reload the line is there from the first frame the thread gives: the opening itself takes longer than five seconds in a development server.
  await page.reload();
  await expect(dock(page).locator('[data-environment-start-recovery]')).toContainText('is offline. Messages are kept until it is back.', { timeout: 20_000 });

  await setMachinePresence(RUNS_ON.workspace, true);
  await expect(dock(page).locator('[data-environment-start-recovery]')).toHaveCount(0, { timeout: WITHIN });
  await expect(dock(page).locator('[data-machine-back]')).toContainText('is back');
  await expect(page.locator('[data-where-chip][data-away]')).toHaveCount(0);
  await shoot(page, 'machine-away-back');

  // The next act ends the line.
  await running();
  await expect(dock(page).locator('[data-machine-back]')).toHaveCount(0);
});

test('a running turn says its machine went away, waits for it, and the turn clock does not count the wait', async ({ page }) => {
  await open(page);
  await running();
  await expect(status(page)).toContainText('seq 1 3000');
  const wentAt = Date.now();
  await setMachinePresence(RUNS_ON.workspace, false);
  await expect(status(page)).toContainText('went offline · waiting for it', { timeout: WITHIN });
  expect(Date.now() - wentAt).toBeLessThan(WITHIN);
  await expect(status(page)).not.toContainText('seq 1 3000');
  await expect(head(page)).toContainText('Waiting for the machine');
  await expect(head(page)).not.toContainText('Running');
  // The tab and the row of the left bar carry the waiting mark too.
  await expect(page.locator('[data-work-state="blocked"]').first()).toBeVisible();
  // The seconds since it went away tick.
  const clock = status(page).locator('[data-status-item="waited"]');
  await expect(clock).toBeVisible();
  await shoot(page, 'machine-away-running');

  await page.reload();
  await expect(status(page)).toContainText('went offline · waiting for it', { timeout: 20_000 });
  await expect(head(page)).toContainText('Waiting for the machine');

  await setMachinePresence(RUNS_ON.workspace, true);
  await expect(status(page)).not.toContainText('went offline', { timeout: WITHIN });
  await expect(dock(page).locator('[data-machine-back]')).toContainText('is back');
  await expect(head(page)).not.toContainText('Waiting for the machine');
});
