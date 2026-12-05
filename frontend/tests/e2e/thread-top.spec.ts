/** The top of a thread, the agents list and the composer of a phone: what a person meets before and while the first work is done. */
import { expect, type Page, test } from '@playwright/test';

import { ago, area, conversation, MAIN, open, shoot, startIdle } from './polish-support.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { agentMessage, command, threadInput, toolCall, turn, userMessage } from '../doubles/thread-rows.ts';
import { ACME, emit, heldRequests, holdRequests, mainArea, PEOPLE, playScene, releaseRequests, signIn } from './support.ts';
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

test('the phone composer is one row of controls with the rest in "More options", and the wide row is as before', async ({ page }) => {
  await open(page);
  const controls = page.locator('[data-screen="thread"] [data-composer-controls]');
  const tops = async () => controls.locator('[data-composer-control]').evaluateAll((nodes) => nodes.filter((node) => node.getBoundingClientRect().width > 0)
    .map((node) => ({ name: node.getAttribute('data-composer-control') ?? '', top: Math.round(node.getBoundingClientRect().top) })));
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(controls).toBeVisible();
  const wide = await tops();
  const names = wide.map((entry) => entry.name);
  for (const name of ['attach', 'where', 'agent', 'model', 'mode', 'plan', 'context', 'send']) expect(names, `${name} stands in the wide row`).toContain(name);
  expect(names).not.toContain('more');
  await page.setViewportSize({ width: 400, height: 860 });
  await expect.poll(async () => (await tops()).some((entry) => entry.name === 'more')).toBe(true);
  const narrow = await tops();
  expect(narrow.map((entry) => entry.name), 'the row is the plus, the model, the approval mode, More, then the ring and Send').toEqual(['attach', 'model', 'mode', 'more', 'context', 'send']);
  expect(new Set(narrow.map((entry) => entry.top)).size, JSON.stringify(narrow)).toBe(1);
  await page.getByRole('button', { name: 'More options', exact: true }).click();
  const list = page.getByRole('dialog', { name: 'More options', exact: true });
  await expect(list).toBeVisible();
  const rows = await list.locator('[data-more-options] > *').evaluateAll((nodes) => nodes.map((node) => node.textContent));
  expect(rows[0]).toMatch(/^Environment/);
  expect(rows[1]).toMatch(/^Agent/);
  expect(rows.some((row) => row.startsWith('Effort'))).toBe(true);
  await expect(list.getByRole('button', { name: /^Plan/ })).toBeVisible();
  // Each control in the list opens its own picker: the agent's list stands over the card.
  await list.getByRole('button', { name: /^Agent:/ }).click();
  await expect(page.getByRole('dialog', { name: 'Agent', exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await shoot(page, 'phone-more');
});

test('a program\'s question card keeps Send answers in view at the foot of its card while the options scroll', async ({ page }) => {
  await playScene(MAIN, 'everything');
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  for (const [width, height] of [[1440, 900], [400, 700]] as const) {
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
    await shoot(page, `question-${width}`);
  }
});
