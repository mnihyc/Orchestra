/** The composer on a phone stands in two rows of narrower controls with nothing behind a menu; a wider screen keeps its one row. */
import { expect, type Locator, type Page, test } from '@playwright/test';

import { MAIN, open, shoot, startIdle } from './polish-support.ts';
import { DOUBLE, emit, PEOPLE } from './support.ts';
import { turn } from '../doubles/thread-rows.ts';
import type { ProviderModel, ThreadOpening } from '../../src/generated/api-types';

startIdle();

const row = (page: Page) => page.getByRole('group', { name: 'Message controls', exact: true });
const names = { agent: 'Scripted agent for the release review and its long name', model: 'Mock Large reasoning model for release work', place: 'Environment of the release review team' };

async function rect(locator: Locator) {
  await expect(locator).toBeVisible();
  const box = await locator.boundingBox();
  expect(box).not.toBeNull();
  return box!;
}
const centre = (box: { y: number; height: number }) => box.y + box.height / 2;

/** The thread's own binding, read as the API answers it, with the long names of an agent, a model and an environment given to it. */
async function longNames(): Promise<void> {
  const login = await fetch(`${DOUBLE}/api/v1/auth/login`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ login: PEOPLE.ada.login, password: PEOPLE.ada.password }) });
  const { access_token: token } = await login.json() as { access_token: string };
  const authorized = { headers: { Authorization: `Bearer ${token}` } };
  const { sync: { thread } } = await (await fetch(`${DOUBLE}/api/v1/threads/${MAIN}/opening`, authorized)).json() as ThreadOpening;
  if (thread.binding === null || thread.environment === null) throw new Error('The main fixture needs its binding and environment');
  const listed = await (await fetch(`${DOUBLE}/api/v1/providers/${thread.binding.provider.id}/models`, authorized)).json() as ProviderModel[] | { items: ProviderModel[] };
  const entry = (Array.isArray(listed) ? listed : listed.items).find((one) => one.model_name === thread.model);
  if (entry === undefined) throw new Error('The provider lists the thread\'s model');
  await fetch(`${DOUBLE}/__double/model/entry`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ model_name: entry.model_name, display_name: names.model, parameters: entry.parameters }) });
  await emit(MAIN, { thread: { binding: { ...thread.binding, agent: { ...thread.binding.agent, name: names.agent } }, environment: { ...thread.environment, name: names.place }, model_display: names.model, effort: 'high' } });
}


for (const longer of [false, true]) {
  test(`at 400 px the composer's controls stand in two rows with every control in view${longer ? ' under long names' : ''}`, async ({ page }) => {
    await page.setViewportSize({ width: 400, height: 860 });
    if (longer) await longNames();
    await open(page);
    const controls = row(page);
    await expect(controls.getByRole('button', { name: /^Approval mode/ })).toBeVisible();
    const frame = await rect(controls);
    const add = await rect(controls.getByRole('button', { name: 'Add to message', exact: true }));
    const where = await rect(controls.getByRole('button', { name: /^Works in/ }));
    const agent = await rect(controls.getByRole('button', { name: /^Agent:/ }));
    const model = await rect(controls.locator('[data-composer-control="model"]').getByRole('button', { name: /^Model:/ }));
    const effort = await rect(controls.getByRole('button', { name: /^Effort:/ }));
    const mode = await rect(controls.getByRole('button', { name: /^Approval mode/ }));
    const plan = await rect(controls.getByRole('button', { name: 'Plan', exact: true }));
    const ring = await rect(controls.getByRole('button', { name: /^Show what fills the context/ }));
    const send = await rect(controls.getByRole('button', { name: 'Send', exact: true }));
    // Row one: the plus, the environment and the agent. Row two: the model, the effort, the mode, Plan, the ring and Send, which ends the row.
    for (const first of [where, agent]) expect(Math.abs(centre(first) - centre(add))).toBeLessThanOrEqual(2);
    for (const second of [effort, mode, plan, ring, send]) expect(Math.abs(centre(second) - centre(model))).toBeLessThanOrEqual(2);
    expect(model.y).toBeGreaterThan(add.y + add.height - 1);
    expect(frame.height).toBeLessThanOrEqual(2 * 32 + 8 + 2);
    expect(where.x + where.width).toBeLessThanOrEqual(agent.x + 1);
    expect(model.x + model.width).toBeLessThanOrEqual(effort.x + 1);
    expect(effort.x + effort.width).toBeLessThanOrEqual(mode.x + 1);
    expect(mode.x + mode.width).toBeLessThanOrEqual(plan.x + 1);
    expect(plan.x + plan.width).toBeLessThanOrEqual(ring.x + 1);
    expect(ring.x + ring.width).toBeLessThanOrEqual(send.x + 1);
    // Send's menu button closes the row at its right edge.
    const more = await rect(controls.getByRole('button', { name: 'More ways to send', exact: true }));
    expect(Math.abs(more.x + more.width - frame.x - frame.width)).toBeLessThanOrEqual(1);
    for (const box of [add, where, agent, model, effort, mode, plan, ring, send, more]) {
      expect(box.x).toBeGreaterThanOrEqual(frame.x - 1);
      expect(box.x + box.width).toBeLessThanOrEqual(frame.x + frame.width + 1);
      expect(box.width).toBeGreaterThan(20);
    }
    // Plan is its icon with its accessible name; nothing of the row is behind a menu, and the two question marks are not drawn.
    await expect(controls.getByRole('button', { name: 'Plan', exact: true })).toHaveText('');
    await expect(controls.getByRole('button', { name: /^More options/ })).toHaveCount(0);
    expect(await controls.locator('[data-help-control]').count()).toBe(0);
    expect(await controls.evaluate((element) => element.querySelectorAll('[data-overflow-trigger]').length)).toBe(0);
    if (longer) {
      // The environment and the agent are cut in their middle; the whole name stays in the control's name and, on hover, its tooltip.
      for (const [button, full] of [[controls.getByRole('button', { name: /^Works in/ }), names.place], [controls.getByRole('button', { name: /^Agent:/ }), names.agent]] as const) {
        const text = button.locator('[data-overflow-text]');
        await expect(text).toHaveAttribute('data-overflow-text', full);
        expect(await text.textContent()).toMatch(/^.+….+$/u);
        await expect(button).toHaveAccessibleName(new RegExp(full));
        await button.hover();
        await expect(page.getByRole('tooltip')).toContainText(full);
        await page.keyboard.press('Escape');
        await expect(page.getByRole('tooltip')).toHaveCount(0);
      }
      // The empty conversation's summary keeps every chip inside the page's 16 px gutter: a long name is cut inside its chip.
      const chips = page.locator('[data-binding-summary] .resource-chip');
      await expect(chips.filter({ hasText: names.place.slice(0, 12) })).toHaveCount(1);
      for (const chip of await chips.all()) {
        const box = await rect(chip);
        expect(box.x).toBeGreaterThanOrEqual(16 - 1);
        expect(box.x + box.width).toBeLessThanOrEqual(400 - 16 + 1);
      }
    }
    await shoot(page, `phone-composer${longer ? '-long' : ''}`);
  });
}

test('at 400 px the composer\'s help is the last entry of the plus menu and opens the same help', async ({ page }) => {
  await page.setViewportSize({ width: 400, height: 860 });
  await open(page);
  const controls = row(page);
  await controls.getByRole('button', { name: 'Add to message', exact: true }).click();
  const items = page.getByRole('menuitem');
  const last = items.last();
  await expect(last).toHaveText('Help with the composer');
  await last.click();
  // The section the question mark's card leads to by its "More": the guide's "Message files".
  await expect(page).toHaveURL(/\/help\/paste-and-upload/u);
  await expect(page.getByRole('heading', { name: 'Message files', exact: true })).toBeVisible();
});

test('at 1440 px the composer keeps its wide rows: its question marks, its Plan words and no phone break', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page);
  const controls = row(page);
  await expect(controls.getByRole('button', { name: /^Approval mode/ })).toBeVisible();
  await expect(controls).not.toHaveAttribute('data-phone-row');
  const order = await controls.locator('[data-composer-control]').evaluateAll((items) => items.map((item) => item.getAttribute('data-composer-control')));
  expect(order).toEqual(['attach', 'where', 'agent', 'model', 'mode', 'plan', 'context', 'send']);
  const boxes = [] as { y: number; height: number }[];
  for (const control of order) boxes.push(await rect(controls.locator(`[data-composer-control="${control}"]`).first()));
  // The chat's cell is about 670 px wide here: the places, the model and the mode stand on one line as before, and Plan and Send follow.
  for (const box of boxes.slice(0, 5)) expect(Math.abs(centre(box) - centre(boxes[0]!))).toBeLessThanOrEqual(2);
  await expect(controls.getByRole('button', { name: 'Plan', exact: true })).toContainText('Plan');
  expect(await controls.locator('[data-help-control]:visible').count()).toBe(2);
  await expect(controls.locator('[data-phone-break]')).toBeHidden();
  expect(await controls.locator('[data-composer-control="attach"]').evaluate((element) => getComputedStyle(element.parentElement!).display)).toBe('flex');
  await controls.getByRole('button', { name: 'Add to message', exact: true }).click();
  await expect(page.getByRole('menuitem', { name: 'Help with the composer' })).toHaveCount(0);
  await shoot(page, 'phone-composer-wide');
});

test('at 1440 px under long names the environment and the agent are cut in their middle, the model at its end, and nothing of the row runs into its neighbour or out of the box', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await longNames();
  await open(page);
  const controls = row(page);
  await expect(controls.getByRole('button', { name: /^Approval mode/ })).toBeVisible();
  await expect(controls).not.toHaveAttribute('data-phone-row');
  const frame = await rect(controls);
  const add = await rect(controls.getByRole('button', { name: 'Add to message', exact: true }));
  const where = await rect(controls.getByRole('button', { name: /^Works in/ }));
  const agent = await rect(controls.getByRole('button', { name: /^Agent:/ }));
  const model = await rect(controls.locator('[data-composer-control="model"]').getByRole('button', { name: /^Model:/ }));
  // The chat's cell is about 670 px wide and the three names need more: each button ends where the next begins, inside the box.
  expect(add.x + add.width).toBeLessThanOrEqual(where.x + 1);
  expect(where.x + where.width).toBeLessThanOrEqual(agent.x + 1);
  expect(agent.x + agent.width).toBeLessThanOrEqual(model.x + 1);
  for (const box of [where, agent, model]) {
    expect(box.x).toBeGreaterThanOrEqual(frame.x - 1);
    expect(box.x + box.width).toBeLessThanOrEqual(frame.x + frame.width + 1);
  }
  // What does not fit is cut inside its own button: the environment and the agent in their middle, so that a path keeps its last
  // directory and an agent the machine it is on, the model at its end; the whole name stays in the control's name and its tooltip.
  for (const [button, full, middle] of [[controls.getByRole('button', { name: /^Works in/ }), names.place, true], [controls.getByRole('button', { name: /^Agent:/ }), names.agent, true], [controls.locator('[data-composer-control="model"]').getByRole('button', { name: /^Model:/ }), names.model, false]] as const) {
    expect(await button.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true);
    if (middle) {
      const text = button.locator('[data-overflow-text]');
      await expect(text).toHaveAttribute('data-overflow-text', full);
      expect(await text.textContent()).toMatch(/^.+….+$/u);
      expect(await text.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true);
    } else expect(await button.locator('span.truncate').evaluate((element) => element.scrollWidth > element.clientWidth)).toBe(true);
    await expect(button).toHaveAccessibleName(new RegExp(full));
    await button.hover();
    await expect(page.getByRole('tooltip')).toContainText(full);
    await page.keyboard.press('Escape');
    await expect(page.getByRole('tooltip')).toHaveCount(0);
  }
  await shoot(page, 'phone-composer-wide-long');
});

test('at 400 px a control that needs the person stays whole: Stop, and the choice of an agent for an unbound thread', async ({ page }) => {
  await page.setViewportSize({ width: 400, height: 860 });
  await longNames();
  await emit(MAIN, { thread: { state: 'running' }, turns: [turn('phone-turn', { ordinal: 1, state: 'running', inputId: 'phone-input' })] });
  await open(page);
  const controls = row(page);
  const stop = await rect(controls.getByRole('button', { name: 'Stop', exact: true }));
  const more = await rect(controls.getByRole('button', { name: 'More ways to send', exact: true }));
  const frame = await rect(controls);
  await expect(controls.getByRole('button', { name: 'Stop', exact: true })).toHaveText('Stop');
  expect(Math.abs(stop.y - more.y)).toBeLessThanOrEqual(1);
  expect(Math.abs(more.x + more.width - frame.x - frame.width)).toBeLessThanOrEqual(1);
  // A thread that is bound to nothing yet keeps the act that binds it, in words, whatever else stands in the row.
  await emit(MAIN, { thread: { state: 'idle', binding: null, environment: null } });
  const choose = controls.getByRole('button', { name: /^Agent: Choose an agent/ });
  await expect(choose).toBeVisible();
  await expect(choose.locator('[data-overflow-text]')).toHaveCount(0);
  await expect(choose).toContainText('Choose an agent');
  expect(await choose.evaluate((button) => button.scrollWidth <= button.clientWidth + 1)).toBe(true);
  const box = await rect(choose);
  expect(box.x + box.width).toBeLessThanOrEqual(frame.x + frame.width + 1);
  await shoot(page, 'phone-composer-unbound');
});
