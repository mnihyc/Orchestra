/** After Send the sent message stands at the top of the view and the view follows the reply as it grows. */
import { expect, type Page, test } from '@playwright/test';

import { ago, area, conversation, MAIN, open, startIdle } from './polish-support.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { backgroundWake, backgroundWork } from '../doubles/background-wake.ts';
import { agentMessage, threadInput, turn, userMessage } from '../doubles/thread-rows.ts';
import { delta, emit, heldRequests, holdRequests, playScene, releaseRequests, threadHeld } from './support.ts';

startIdle();

const composer = (page: Page) => page.getByRole('textbox', { name: 'Message to the agent' });

/** Where the view stands, and where the row holding `text` stands in it (its top and bottom against the view's). */
async function view(page: Page, text: string | null) {
  return area(page).evaluate((port, find) => {
    const box = port.getBoundingClientRect();
    const row = find === null ? null : [...port.querySelectorAll<HTMLElement>('li[data-index], [data-sent-message]')].reverse().find((item) => item.textContent.includes(find)) ?? null;
    const at = row?.getBoundingClientRect() ?? null;
    return { top: Math.round(port.scrollTop), height: port.scrollHeight, client: port.clientHeight, fromEnd: Math.round(port.scrollHeight - port.scrollTop - port.clientHeight),
      jump: document.querySelectorAll('[data-follow-button]').length, rowTop: at === null ? null : Math.round(at.top - box.top), rowBottom: at === null ? null : Math.round(at.bottom - box.top) };
  }, text);
}

/** A turn that nobody asked for: a system input that starts it, and its answer. */
async function woken(n: number) {
  const at = ago(60_000 - n * 1_000);
  await emit(MAIN, {
    inputs: [{ ...threadInput(`w${n}-in`, 'Woken by background work.', { author: null, position: String(100 + n), state: 'delivered', source: 'system' }), turn_id: `w${n}-t`, delivered_at: at }],
    turns: [turn(`w${n}-t`, { ordinal: 50 + n, state: 'completed', inputId: `w${n}-in`, startedAt: at, completedAt: at })],
    items: [agentMessage(`w${n}-a`, `Background work ${n} is done. ${'It reports a few lines of what it found. '.repeat(6)}`, { turn: `w${n}-t`, phase: 'final', at })],
  });
}

for (const variant of [
  { name: 'plain', reload: false, wokenTurns: 0, rows: 40, starting: false },
  { name: 'reloaded', reload: true, wokenTurns: 0, rows: 40, starting: false },
  { name: 'woken', reload: false, wokenTurns: 3, rows: 40, starting: false },
  { name: 'woken and reloaded', reload: true, wokenTurns: 3, rows: 40, starting: false },
  { name: 'long, woken and reloaded', reload: true, wokenTurns: 3, rows: 400, starting: false },
  { name: 'long, starting step', reload: true, wokenTurns: 3, rows: 400, starting: true },
  { name: 'second tab', reload: true, wokenTurns: 3, rows: 40, starting: true, tab: true },
  { name: 'End then Home', reload: true, wokenTurns: 3, rows: 40, starting: true, keys: true },
  { name: 'background work', reload: true, wokenTurns: 3, rows: 40, starting: true, background: true },
  { name: 'kept place', reload: true, wokenTurns: 3, rows: 400, starting: true, kept: true },
]) test(`after Send the sent message is at the top of the view and the reply is followed to its last line (${variant.name})`, async ({ page, context }) => {
  test.setTimeout(240_000);
  await playScene(MAIN, 'long', variant.rows);
  await open(page);
  await expect(conversation(page)).toBeVisible();
  await expect.poll(async () => (await view(page, null)).fromEnd).toBeLessThan(4);
  for (let n = 1; n <= variant.wokenTurns; n += 1) {
    await woken(n);
    await expect(conversation(page).getByText(`Background work ${n} is done.`)).toBeVisible();
    await page.waitForTimeout(500);
    const state = await view(page, `Background work ${n} is done.`);
    expect(state.fromEnd, `a reader at the end follows woken turn ${n}`).toBeLessThan(4);
  }
  if ('kept' in variant) {
    // The reader scrolled up from the end (a kept place), and the page is opened anew: it holds a window around that place.
    for (let n = 0; n < 6; n += 1) { await area(page).evaluate((port) => { port.scrollTop = 0; }); await page.waitForTimeout(900); }
    await area(page).evaluate((port) => { port.scrollTop = 900; });
    await page.waitForTimeout(1_200);
  }
  if (variant.reload) { await page.reload(); await expect(conversation(page)).toBeVisible(); await page.waitForTimeout(1_500); }
  if ('background' in variant) {
    const tasks = [backgroundWork({ id: 'b1', item_id: 'b1-i', label: 'Build slugify' }), backgroundWork({ id: 'b2', item_id: 'b2-i', kind: 'subagent', label: 'Wordcount reviewer', can_end: false })];
    await emit(MAIN, { thread: { state: 'idle', background: backgroundWake({ tasks }) } });
    await page.waitForTimeout(500);
  }
  if ('tab' in variant) {
    const other = await context.newPage();
    await other.goto(`/thread/${MAIN}`);
    await expect(conversation(other)).toBeVisible();
    await area(other).evaluate((port) => { port.scrollTop = Math.floor(port.scrollHeight / 2); });
    await page.bringToFront();
    await page.waitForTimeout(500);
  }
  if ('keys' in variant) {
    await area(page).hover();
    await page.keyboard.press('Home'); await page.waitForTimeout(600);
    await page.keyboard.press('End'); await page.waitForTimeout(600);
  }
  const words = `Count to sixty ${variant.name}`;
  await composer(page).fill(words);
  await composer(page).press('Enter');
  await expect(page.locator('[data-sent-message]').filter({ hasText: words })).toBeVisible();
  const input = (await threadHeld(MAIN)).inputs.find((held) => held.content[0]?.text === words);
  expect(input).toBeDefined();
  await page.waitForTimeout(1_000);
  const sent = await view(page, words);
  expect(sent.rowTop, 'the sent message stands at the top of the view within a second of Send').not.toBeNull();
  expect(Math.abs(sent.rowTop!)).toBeLessThan(8);
  expect(sent.jump, 'no jump button while the sent message is held at the top and the reader has not moved').toBe(0);
  // The agent takes it: the turn starts, its message stands in the conversation, and the reply streams in.
  const began = new Date().toISOString();
  if (variant.starting) {
    await emit(MAIN, { turns: [turn('s-t', { ordinal: 99, state: 'starting', inputId: input!.id, startedAt: began })], thread: { state: 'starting' } });
    await page.waitForTimeout(800);
  }
  await emit(MAIN, {
    items: [userMessage('s-u', words, { author: ADA, turn: 's-t', inputId: input!.id, at: began }), agentMessage('s-a', '', { turn: 's-t', status: 'in_progress', at: began })],
    turns: [turn('s-t', { ordinal: 99, state: 'running', inputId: input!.id, startedAt: began, phase: { kind: 'working', since: began } })],
    inputs: [{ ...threadInput(input!.id, words, { author: ADA, position: '99', state: 'delivered' }), turn_id: 's-t', delivered_at: began }],
    thread: { state: 'running' },
  });
  await expect(conversation(page).getByText(words)).toBeVisible();
  await page.waitForTimeout(500);
  let text = '', offset = 0;
  for (let n = 1; n <= 60; n += 1) {
    const piece = `${n}\n\n`;
    await delta(MAIN, { item_id: 's-a', field: 'text', offset, len: piece.length, data: piece });
    offset += piece.length; text += piece;
    if (n % 10 === 0) await page.waitForTimeout(150);
  }
  await expect.poll(async () => { const state = await view(page, '60'); return state.rowBottom !== null && state.rowBottom <= state.client + 2 && state.rowBottom > 0; }, { message: 'the last streamed line is in view at the end of the stream', timeout: 3_000 }).toBe(true);
  await emit(MAIN, { items: [agentMessage('s-a', text, { turn: 's-t', phase: 'final', at: began })], turns: [turn('s-t', { ordinal: 99, state: 'completed', inputId: input!.id, startedAt: began, completedAt: new Date().toISOString() })], thread: { state: 'idle' } });
  await page.waitForTimeout(500);
});

test('rows that arrive while the page holds a window that is not the newest are counted on the round button', async ({ page }) => {
  test.setTimeout(240_000);
  await playScene(MAIN, 'long', 400);
  await open(page);
  await expect(conversation(page)).toBeVisible();
  for (let n = 0; n < 6; n += 1) { await area(page).evaluate((port) => { port.scrollTop = 0; }); await page.waitForTimeout(900); }
  await area(page).evaluate((port) => { port.scrollTop = 900; });
  await page.waitForTimeout(1_200);
  await page.reload();
  await expect(conversation(page)).toBeVisible();
  await expect(page.locator('[data-follow-button]')).toBeVisible();
  await expect(page.locator('[data-follow-row]')).not.toContainText(/\d/u);
  await woken(1);
  await woken(2);
  await expect(page.locator('[data-follow-row]')).toContainText(/^[1-9]\d*$/u);
});

test('a reader who scrolls up by hand just after Send is left where they put the view when the server confirms the message', async ({ page }) => {
  test.setTimeout(240_000);
  await playScene(MAIN, 'long', 40);
  await open(page);
  await expect(conversation(page)).toBeVisible();
  await expect.poll(async () => (await view(page, null)).fromEnd).toBeLessThan(4);
  // The server keeps the message a while before it answers: the page shows it as sent, and the reader moves on.
  await holdRequests('^POST /threads/[^/]+/inputs');
  const words = 'Count to sixty, but I am reading above';
  await composer(page).fill(words);
  await composer(page).press('Enter');
  await expect(page.locator('[data-sent-message]').filter({ hasText: words })).toBeVisible();
  await area(page).hover();
  await page.mouse.wheel(0, -900);
  await expect.poll(async () => (await view(page, null)).jump).toBe(1);
  const left = (await view(page, null)).top;
  await expect.poll(async () => (await heldRequests())['^POST /threads/[^/]+/inputs']).toBe(1);
  await releaseRequests();
  await expect.poll(async () => (await threadHeld(MAIN)).inputs.some((held) => held.content[0]?.text === words)).toBe(true);
  await page.waitForTimeout(1_500);
  const after = await view(page, null);
  expect(Math.abs(after.top - left), 'the view stays where the reader put it').toBeLessThan(4);
  expect(after.jump).toBe(1);
});
