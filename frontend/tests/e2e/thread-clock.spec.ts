/** The clock of the status line: one clock that ticks, from the start of the turn while the agent works and from the oldest waiting request while it waits for a person. */
import { expect, type Page, test } from '@playwright/test';

import { ago, MAIN, open, shoot, startIdle } from './polish-support.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { command, threadInput, turn, userMessage } from '../doubles/thread-rows.ts';
import { emit } from './support.ts';

startIdle();

const status = (page: Page) => page.locator('[data-status-line]');

/** The seconds a clock reads: "11s", "1m 5s" or "7m". */
function seconds(text: string): number {
  const found = /(?:(\d+)h\s*)?(?:(\d+)m\s*)?(?:(\d+)s)?$/u.exec(text.trim());
  return Number(found?.[1] ?? 0) * 3600 + Number(found?.[2] ?? 0) * 60 + Number(found?.[3] ?? 0);
}

async function running(started: string, more: { waitingSince?: string; approval?: boolean } = {}): Promise<void> {
  await emit(MAIN, {
    items: [userMessage('c-u1', 'Build the module', { author: ADA, turn: 'c-t1', inputId: 'c-in1', at: started }), command('c-c1', { command: 'npm test', exit: null, turn: 'c-t1', status: 'in_progress', at: started })],
    turns: [turn('c-t1', { ordinal: 1, state: 'running', inputId: 'c-in1', startedAt: started, phase: { kind: 'working', since: started }, ...(more.waitingSince === undefined ? {} : { waitingSince: more.waitingSince }) })],
    inputs: [{ ...threadInput('c-in1', 'Build the module', { author: ADA, position: '1', state: 'delivered' }), turn_id: 'c-t1', delivered_at: started }],
    thread: { state: more.approval === true ? 'waiting_approval' : 'running' },
  });
}

test('the status line has one clock that ticks: the time since the turn started while the agent works, and since the oldest request while it waits, the same after a reload', async ({ page }) => {
  await open(page);
  await running(ago(7 * 60_000));
  const clock = status(page).locator('[data-status-item="elapsed"]');
  await expect(clock).toBeVisible();
  const first = seconds(await clock.innerText());
  expect(first).toBeGreaterThanOrEqual(7 * 60);
  await expect.poll(async () => seconds(await clock.innerText()), { timeout: 10_000 }).toBeGreaterThan(first);
  await shoot(page, 'clock-working');

  // The agent now waits for a person: the clock reads how long the request has waited, and goes on ticking.
  await running(ago(7 * 60_000), { waitingSince: ago(65_000), approval: true });
  await expect(status(page)).toContainText('Needs your input');
  await page.waitForTimeout(3_000);
  await shoot(page, 'clock-waiting');
  await expect.poll(async () => seconds(await clock.innerText()), { timeout: 10_000 }).toBeLessThan(120);
  const waiting = seconds(await clock.innerText());
  expect(waiting).toBeGreaterThanOrEqual(65);
  await expect.poll(async () => seconds(await clock.innerText()), { timeout: 10_000 }).toBeGreaterThan(waiting);

  await page.reload();
  await expect(status(page)).toContainText('Needs your input');
  const reloaded = seconds(await clock.innerText());
  expect(reloaded).toBeGreaterThanOrEqual(waiting);
  expect(reloaded).toBeLessThan(waiting + 30);
});
