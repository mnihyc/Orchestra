/** A short thread whose older rows are still to come keeps the reader's place when they arrive. */
import { expect, type Page, test } from '@playwright/test';

import { area, conversation, MAIN, open, startIdle } from './polish-support.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { agentMessage, command, threadInput, turn, userMessage } from '../doubles/thread-rows.ts';
import { emit, heldRequests, holdRequests, releaseRequests } from './support.ts';

startIdle();

/** Three turns of work: the newest 200 rows are the last turn's commands folded into one line and its answer, the rest is older. */
async function history() {
  for (let n = 1; n <= 3; n += 1) {
    const at = new Date(Date.now() - (4 - n) * 3_600_000).toISOString();
    const id = `o${n}`;
    await emit(MAIN, {
      inputs: [{ ...threadInput(`${id}-in`, `Task ${n}: run the numbered steps.`, { author: ADA, position: String(n), state: 'delivered' }), turn_id: `${id}-t`, delivered_at: at }],
      turns: [turn(`${id}-t`, { ordinal: n, state: 'completed', inputId: `${id}-in`, startedAt: at, completedAt: at })],
      items: [
        userMessage(`${id}-u`, `Task ${n}: run the numbered steps.`, { author: ADA, turn: `${id}-t`, inputId: `${id}-in`, at }),
        ...Array.from({ length: n === 3 ? 215 : 3 }, (_, step) => command(`${id}-c${step}`, { command: `echo step ${n}-${step}`, output: `step ${n}-${step}`, exit: 0, turn: `${id}-t`, at })),
        agentMessage(`${id}-a`, `Task ${n} is done.${n === 3 ? '\n\nThe steps ran in order and each printed its number.'.repeat(8) : ''}`, { turn: `${id}-t`, phase: 'final', at }),
      ],
      thread: { state: 'idle' },
    });
  }
}

/** The row at the reader's eye: the first row whose bottom is below the view's top, and where its top stands against the view's. */
const ANSWER = 'Task 3 is done.';
const eye = (page: Page, named: string | null = null) => area(page).evaluate((port, name) => {
  const box = port.getBoundingClientRect();
  const rows = [...port.querySelectorAll<HTMLElement>('li[data-index]')];
  const row = name === null ? rows.find((item) => item.getBoundingClientRect().bottom > box.top + 4) : rows.find((item) => item.textContent.startsWith(name));
  return { key: row?.textContent.slice(0, 40) ?? null, top: row === undefined ? null : Math.round(row.getBoundingClientRect().top - box.top), scrollTop: Math.round(port.scrollTop), height: port.scrollHeight };
}, named);

test('the first wheel up from the end of a short thread keeps the row under the eye where it is while older rows come in', async ({ page }) => {
  test.setTimeout(120_000);
  // A view whose thread is only a little longer than itself: the end is further than the page's slack from the first row.
  await page.setViewportSize({ width: 1440, height: 590 });
  await history();
  // The older rows take a moment to arrive, as they do from a server: the reader's wheel has gone its way by then.
  await holdRequests('^GET /threads/[^/]+/items\\?before=');
  await open(page);
  await expect(conversation(page)).toBeVisible();
  await page.waitForTimeout(1_500);
  const before = await area(page).evaluate((port) => ({ height: port.scrollHeight, client: port.clientHeight, top: port.scrollTop }));
  await area(page).hover();
  await page.mouse.wheel(0, -300);
  await expect.poll(async () => (await heldRequests())['^GET /threads/[^/]+/items\\?before=']).toBeGreaterThanOrEqual(1);
  await expect.poll(async () => (await eye(page)).scrollTop, { message: 'the wheel has taken the view to the top' }).toBe(0);
  const first = await eye(page, ANSWER);
  await releaseRequests();
  await expect.poll(async () => (await eye(page)).height, { timeout: 8_000 }).toBeGreaterThan(before.height + 200);
  await page.waitForTimeout(800);
  const after = await eye(page, ANSWER);
  expect(after.scrollTop, `the view was thrown to the top: ${JSON.stringify({ before, first, after })}`).toBeGreaterThan(50);
  expect(after.key, JSON.stringify({ before, first, after })).toBe(first.key);
  expect(Math.abs((after.top ?? 0) - (first.top ?? 0)), JSON.stringify({ first, after })).toBeLessThan(8);
});
