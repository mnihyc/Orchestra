/** The top of a thread, the agents list and the composer of a phone: what a person meets before and while the first work is done. */
import { expect, type Page, test } from '@playwright/test';

import { ago, area, conversation, MAIN, open, shoot, startIdle } from './polish-support.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { agentMessage, approvalItem, command, harnessApproval, threadInput, toolCall, turn, userMessage } from '../doubles/thread-rows.ts';
import { ACME, addApproval, emit, heldRequests, holdRequests, mainArea, PEOPLE, playScene, releaseRequests, signIn } from './support.ts';
import { startDialog } from './start-support.ts';
import type { BindingOptions } from '../../src/generated/api-types';

startIdle();

const LONG = 'Both commands ran. The first one completed and printed waited, so the harness refused nothing and the second one finished after it, which is the whole of the result of this sub-agent.';

async function twoDoneAgents(): Promise<void> {
  const started = ago(187_000), ended = ago(120_000);
  const worker = (id: string, task: string, stream: string) => toolCall(id, { kind: 'subagent', child_stream: stream, name: task, role: 'general-purpose', prompt: task, state: 'completed' },
    { title: task, status: 'completed', turn: 'c-t1', at: started });
  await emit(MAIN, {
    items: [userMessage('c-u1', 'Count lines in two files', { author: ADA, turn: 'c-t1', inputId: 'c-in1', at: started }),
      worker('w-1', 'Count lines of slugify.js', 'sub:one'), worker('w-2', 'Count lines of wordcount.js', 'sub:two'),
      agentMessage('m-1', LONG, { stream: 'sub:one', turn: 'c-t1', at: ended }), agentMessage('m-2', LONG, { stream: 'sub:two', turn: 'c-t1', at: ended })],
    turns: [turn('c-t1', { ordinal: 1, state: 'completed', inputId: 'c-in1', startedAt: started, completedAt: ended })],
    inputs: [{ ...threadInput('c-in1', 'Count lines in two files', { author: ADA, position: '1', state: 'delivered' }), turn_id: 'c-t1', delivered_at: started }],
    thread: { state: 'idle' },
  });
}

test('a click on the name of a done sub-agent opens it although the hint of its own result line lies over it, and the page does not move', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  await twoDoneAgents();
  await page.getByRole('button', { name: /^Agents/u }).click();
  const panel = page.locator('[data-agents-panel]');
  await expect(panel).toBeVisible();
  // Rest the pointer on the row's result line until the hint of its cut words stands over the row.
  const result = panel.locator('[data-agent="w-1"] button > span:last-child');
  await result.hover();
  const hint = page.locator('[data-overflow-tooltip]');
  await expect(hint).toBeVisible();
  const name = panel.locator('[data-agent="w-1"] [data-overflow-text]');
  const [over, target] = [await hint.boundingBox(), await name.boundingBox()];
  expect(over).not.toBeNull(); expect(target).not.toBeNull();
  // The hint covers the row's own name (this is the cause), and a real pointer click on that name still opens it.
  expect(over!.y < target!.y + target!.height && over!.y + over!.height > target!.y).toBe(true);
  await page.mouse.click(target!.x + 20, target!.y + target!.height / 2);
  await expect(panel).toBeHidden();
  await expect(page.locator('[data-thread-header]').getByRole('button', { name: /^Back to/u })).toBeVisible();
  await shoot(page, 'agents-done');
  // Using the list leaves the page's root where it was.
  expect(await page.evaluate(() => [document.documentElement.scrollTop, document.body.scrollTop, scrollY])).toEqual([0, 0, 0]);
});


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
        agentMessage(`${id}-a`, `Task ${n} is done.${n === 3 ? '\n\nThe steps ran in order and each printed its number.'.repeat(60) : ''}`, { turn: `${id}-t`, phase: 'final', at }),
      ],
      thread: { state: 'idle' },
    });
  }
}

test('the reader\'s wheel wins while older rows of a reloaded thread arrive: the view does not go back to the end', async ({ page }) => {
  test.setTimeout(120_000);
  await page.setViewportSize({ width: 1440, height: 900 });
  await history();
  await holdRequests('^GET /threads/[^/]+/items\\?before=');
  await open(page);
  await expect(conversation(page)).toBeVisible();
  await page.waitForTimeout(1_500);
  const room = () => area(page).evaluate((port) => ({ below: Math.round(port.scrollHeight - port.clientHeight - port.scrollTop), top: Math.round(port.scrollTop), height: port.scrollHeight }));
  const before = await room();
  expect(before.top, JSON.stringify(before)).toBeGreaterThan(600);
  await area(page).hover();
  await page.mouse.wheel(0, -200);
  await expect.poll(async () => (await room()).below).toBeGreaterThan(150);
  const away = await room();
  await expect.poll(async () => (await heldRequests())['^GET /threads/[^/]+/items\\?before=']).toBeGreaterThanOrEqual(0);
  await releaseRequests();
  await page.waitForTimeout(3_000);
  const after = await room();
  // Older rows came in above (the height grew or not); the reader is still about 200 px from the end, not at it.
  expect(after.below, JSON.stringify({ before, away, after })).toBeGreaterThan(150);
});

/** The topic's start dialog, where the person may make no environment because no host may be used. */
async function startWhereNoHostIsUsable(page: Page, environments: 'kept' | 'none'): Promise<void> {
  await page.route('**/api/v1/nodes/*/binding/options**', async (route) => {
    const response = await route.fetch();
    if (!response.ok()) { await route.fulfill({ response }); return; }
    const options = await response.json() as BindingOptions;
    await route.fulfill({ response, json: { ...options, can_create: { allowed: false, missing: [] }, hosts: [], ...(environments === 'none' ? { environments: [] } : {}) } });
  });
  await signIn(page, PEOPLE.ada);
  await page.goto(`/topic/${ACME.fixLogin}`);
  await mainArea(page).getByRole('tab', { name: /^Threads/ }).click();
  await page.getByRole('tabpanel', { name: /^Threads/ }).getByRole('button', { name: 'New thread', exact: true }).click();
  await expect(startDialog(page)).toBeVisible();
  await startDialog(page).getByRole('button', { name: 'Options', exact: true }).click();
  await expect(startDialog(page).locator('[data-start-where]')).toBeVisible();
}

test('the start dialog says no host can make a new environment only where no environment can be chosen', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await startWhereNoHostIsUsable(page, 'kept');
  // An environment is chosen and the thread can be made: nothing about hosts stands in the way.
  await expect(startDialog(page).getByText(/No host you may use can make a new environment/)).toHaveCount(0);
});

test('the start dialog says it where there is no environment at all to choose', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await startWhereNoHostIsUsable(page, 'none');
  await expect(startDialog(page).getByText(/No host you may use can make a new environment/)).toBeVisible();
});

test('the Stop in a sub-agent\'s own view says it stops the whole turn and every sub-agent of it', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  const started = ago(60_000);
  const worker = (id: string, task: string, stream: string) => toolCall(id, { kind: 'subagent', child_stream: stream, name: task, role: 'general-purpose', prompt: task, state: 'running' },
    { title: task, status: 'in_progress', turn: 'c-t1', at: started });
  await emit(MAIN, {
    items: [userMessage('c-u1', 'Build two modules', { author: ADA, turn: 'c-t1', inputId: 'c-in1', at: started }), worker('w-1', 'Build slugify module', 'sub:one'), worker('w-2', 'Build wordcount module', 'sub:two')],
    turns: [turn('c-t1', { ordinal: 1, state: 'running', inputId: 'c-in1', startedAt: started, phase: { kind: 'working', since: started } })],
    inputs: [{ ...threadInput('c-in1', 'Build two modules', { author: ADA, position: '1', state: 'delivered' }), turn_id: 'c-t1', delivered_at: started }],
    thread: { state: 'running' },
  });
  await page.getByRole('button', { name: /^2 agents/u }).click();
  await page.locator('[data-agent="w-1"] [data-overflow-text]').click();
  const stop = page.locator('[data-agent-status]').getByRole('button', { name: 'Stop the turn', exact: true });
  await expect(stop).toBeVisible();
  await stop.hover();
  await expect(page.getByRole('tooltip').filter({ hasText: 'Stops the whole turn and every sub-agent in it' })).toBeVisible();
});

test('a new thread draws no tool connection line and no summary strip before its first finished turn, and Diagnostics folds the connection under a chevron', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  const thread = page.locator('[data-screen="thread"]');
  await expect(page.locator('[data-thread-header]')).toBeVisible();
  await page.waitForTimeout(1_500);
  await expect(thread.getByText('Tool connection', { exact: true })).toHaveCount(0);
  await expect(thread.locator('[data-summary-inspector]:not(:empty)')).toHaveCount(0);
  expect(await thread.evaluate((root) => root.querySelectorAll('details').length)).toBe(0);
  await shoot(page, 'top-quiet');
  // Under Diagnostics the ordinary connection is one line behind the product's chevron, never the browser's triangle.
  await page.locator('[data-thread-header] [data-thread-detail]').getByRole('combobox').click();
  await page.getByRole('option', { name: 'Diagnostics', exact: true }).click();
  const fold = thread.getByRole('button', { name: 'Tool connection', exact: true });
  await expect(fold).toBeVisible();
  await shoot(page, 'top-diagnostics');
  await expect(fold).toHaveAttribute('aria-expanded', 'false');
  expect(await thread.evaluate((root) => root.querySelectorAll('details').length)).toBe(0);
});

test('a program\'s question card keeps Send answers in view at the foot of its card while the options scroll', async ({ page }) => {
  await playScene(MAIN, 'everything');
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  // The phone's size is 400x700, and a short phone 400x600: the card gives way inside itself and its foot stays in view.
  for (const [width, height] of [[1440, 900], [400, 700], [400, 600]] as const) {
    await page.setViewportSize({ width, height });
    const pinned = page.locator('[data-pinned-approvals]');
    await expect(pinned).toBeVisible();
    // The oldest waiting request stands first; the question is the fourth.
    if (width === 1440) for (let step = 0; step < 3; step += 1) await pinned.locator('[data-approval-pager] button').last().evaluate((button: HTMLElement) => { button.click(); });
    const card = pinned.getByRole('region', { name: 'The agent asks you' });
    await expect(card).toBeVisible();
    const send = card.getByRole('button', { name: 'Send answers', exact: true });
    await expect(send).toBeVisible();
    await expect(send).toBeInViewport({ ratio: 1 });
    const [box, foot] = [await card.boundingBox(), await send.boundingBox()];
    expect(foot!.y + foot!.height).toBeLessThanOrEqual(box!.y + box!.height + 1);
    // The options are in a box of their own that scrolls; the act is not in it.
    expect(await card.locator('[data-approval-fields]').evaluate((fields) => fields.scrollHeight >= fields.clientHeight && !fields.contains(document.querySelector('[data-approval-form] button[type="submit"]')))).toBe(true);
    await shoot(page, `question-${width}x${height}`);
  }
});

test('a docked question takes the height of its options where the phone has the room', async ({ page }) => {
  const approval = harnessApproval('two-options', { threadId: MAIN, itemId: 'two-options-item', title: 'The agent asks you', requester: ADA,
    request: { request_kind: 'user_input', options: [], detail: { questions: [{ id: 'q1', header: 'Framework', question: 'Which test framework should be used?',
      options: [{ label: 'Vitest', description: 'Fast, made for Vite' }, { label: 'Jest', description: 'The old default' }], multiple: false, allow_other: false }] } } });
  await addApproval(approval);
  await emit(MAIN, { items: [approvalItem('two-options-item', approval.id, { turn: 'two-options-turn' })],
    turns: [turn('two-options-turn', { ordinal: 1, state: 'running', inputId: 'two-options-input' })], thread: { state: 'waiting_approval' } });
  await page.setViewportSize({ width: 400, height: 860 });
  await open(page);
  const card = page.locator('[data-pinned-approvals]').getByRole('region', { name: 'The agent asks you' });
  await expect(card).toBeVisible();
  const fields = card.locator('[data-approval-fields]');
  // Both options show whole, nothing scrolls inside the card, and the foot stays in view.
  for (const name of ['Vitest', 'Jest']) await expect(card.getByText(name, { exact: true })).toBeInViewport({ ratio: 1 });
  expect(await fields.evaluate((box) => box.scrollHeight <= box.clientHeight + 1)).toBe(true);
  await expect(card.getByRole('button', { name: 'Send answers', exact: true })).toBeInViewport({ ratio: 1 });
  await shoot(page, 'question-two-options-400x860');
  await page.setViewportSize({ width: 400, height: 600 });
  await expect(card.getByRole('button', { name: 'Send answers', exact: true })).toBeInViewport({ ratio: 1 });
});

/** A long reading with a four-option question waiting under it, as a phone shows it: the person's message has scrolled above the view. */
async function longReadingWithQuestion(): Promise<void> {
  const started = ago(600_000);
  const option = (label: string, description: string) => ({ label, description });
  const approval = harnessApproval('four-options', { threadId: MAIN, itemId: 'four-options-item', title: 'The agent asks you', requester: ADA,
    request: { request_kind: 'user_input', options: [], detail: { questions: [{ id: 'q1', header: 'Framework', question: 'Which test framework should be used for the new package?',
      options: [option('Vitest', 'Fast, made for Vite, shares the build configuration of the application and runs in watch mode by default'),
        option('Jest', 'The old default of the ecosystem, with the most plugins and the longest history of use in large projects'),
        option('Node test runner', 'Built into the runtime, nothing to install, fewer features for mocking and for coverage reports'),
        option('Playwright test', 'Runs in a real browser, slower to start, the closest to what a person using the page sees')], multiple: false, allow_other: false }] } } });
  await addApproval(approval);
  await emit(MAIN, {
    items: [userMessage('q-u1', 'Add tests to the new package', { author: ADA, turn: 'q-t1', inputId: 'q-in1', at: started }),
      ...Array.from({ length: 24 }, (_, n) => agentMessage(`q-m${n}`, `Step ${n + 1} of the work is described here at some length so that the reading is longer than a phone screen.`.repeat(3), { turn: 'q-t1', at: started })),
      approvalItem('four-options-item', approval.id, { turn: 'q-t1' })],
    turns: [turn('q-t1', { ordinal: 1, state: 'running', inputId: 'q-in1', startedAt: started })],
    inputs: [{ ...threadInput('q-in1', 'Add tests to the new package', { author: ADA, position: '1', state: 'delivered' }), turn_id: 'q-t1', delivered_at: started }],
    thread: { state: 'waiting_approval' },
  });
}

for (const [height, shown] of [[700, 2], [860, 3]] as const) {
  test(`at 400x${height} a docked four-option question has the room: the bars above the conversation stay three and ${shown} options show whole`, async ({ page }) => {
    await page.setViewportSize({ width: 400, height });
    await longReadingWithQuestion();
    await open(page);
    const card = page.locator('[data-pinned-approvals]').getByRole('region', { name: 'The agent asks you' });
    await expect(card).toBeVisible();
    const scroller = area(page);
    await scroller.evaluate((element) => { element.scrollTop = 600; });
    await page.waitForTimeout(800);
    const folder = process.env.PHONE_HEAD_SHOTS;
    if (folder !== undefined && height === 700) for (const [width, tall, scheme] of [[400, 700, 'light'], [400, 700, 'dark'], [400, 860, 'light'], [400, 860, 'dark'], [768, 900, 'light'], [1440, 900, 'light']] as const) {
      await page.setViewportSize({ width, height: tall });
      await page.emulateMedia({ colorScheme: scheme });
      await page.waitForTimeout(1_200);
      await page.screenshot({ path: `${folder}/${process.env.PHONE_HEAD_STAGE ?? 'after'}-${width}x${tall}-${scheme}.png` });
    }
    await page.emulateMedia({ colorScheme: 'light' });
    await page.setViewportSize({ width: 400, height });
    await page.waitForTimeout(800);
    // Three bars: the app bar, one row of the pane icons with the tabs, and the thread's own row. The person's last message does not stand over the conversation while a card waits.
    const top = (await scroller.boundingBox())!.y;
    const [tabs, icons] = [(await page.locator('[data-mobile-main-tabs]').boundingBox())!, (await page.locator('[data-narrow-containers]').boundingBox())!];
    expect(icons.y).toBeGreaterThanOrEqual(tabs.y - 1);
    expect(icons.y + icons.height).toBeLessThanOrEqual(tabs.y + tabs.height + 1);
    for (const button of await page.locator('[data-narrow-containers] button').all()) expect((await button.boundingBox())!.width).toBeGreaterThanOrEqual(43);
    await expect(page.locator('[data-sticky-prompt]')).toBeHidden();
    // The app bar, the row of the pane icons and the tabs (44 px touch targets), and the thread's own title row.
    expect(top).toBeLessThanOrEqual(36 + 44 + 36 + 4);
    const send = card.getByRole('button', { name: 'Send answers', exact: true });
    await expect(send).toBeInViewport({ ratio: 1 });
    let whole = 0;
    for (const name of ['Vitest', 'Jest', 'Node test runner', 'Playwright test']) {
      const seen = await card.getByText(name, { exact: true }).evaluate((element) => {
        const [box, fields] = [element.getBoundingClientRect(), element.closest('[data-approval-fields]')!.getBoundingClientRect()];
        return box.top >= fields.top - 1 && box.bottom <= fields.bottom + 1;
      });
      if (seen) whole += 1;
    }
    // The room of 700 px has the card, the conversation's floor of 64 px, the composer and its status line: two options show with their names at 700 px and three at 860 px; the next is cut by the conversation's floor.
    expect(whole).toBeGreaterThanOrEqual(shown);
    test.info().annotations.push({ type: 'measured', description: JSON.stringify({ top, card: Math.round((await card.boundingBox())!.height), whole }) });
    // At rest an option's description takes two lines at most, carries its whole text as a title, and opens whole while its option has the focus.
    const description = card.locator('[data-choice-description]').first();
    const lines = () => description.evaluate((element) => element.getBoundingClientRect().height);
    expect(await lines()).toBeLessThanOrEqual(2 * 20 + 1);
    await expect(description.locator('[title]').first()).toHaveAttribute('title', /Fast, made for Vite.*by default/u);
    await card.getByRole('radio', { name: /Vitest/ }).focus();
    expect(await lines()).toBeGreaterThan(2 * 20 + 1);
  });
}
