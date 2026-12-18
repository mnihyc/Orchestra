/** A model pool in a thread's Model choice: offered beside the providers' models where it has a member the agent can run, chosen by name or from the list, kept by the thread that is made on it, and said in the thread's head. */
import { expect, type Page, test } from '@playwright/test';

import english from '../../src/i18n/en.json' with { type: 'json' };
import type { ForkRequest } from '../../src/generated/api-types.ts';
import { agentMessage, turn } from '../doubles/thread-rows.ts';
import { ACME, emit, PEOPLE, scenario, signIn, mainArea } from './support.ts';
import { boundToPool, offerPools, requestsOf } from './start-support.ts';
import { id, RUNS_ON } from '../doubles/fixtures.ts';

/** The fake world has no kind of identifier for a pool of its own: these two stand apart from every other. */
const FAST = id(0x2b, 1);
const ELSEWHERE = id(0x2b, 2);

/** What the server lists of a pool it offers: its policy, its size and the members the agent programs can run. */
const pools = [
  { pool: { id: FAST, name: 'Fast models' }, policy: { type: 'least_cost' }, members: 3,
    fits: [{ provider_id: RUNS_ON.openAiKey, model_name: 'gpt-5.4-mini', agent_ids: [RUNS_ON.codex] }, { provider_id: RUNS_ON.openAiKey, model_name: 'gpt-5.4', agent_ids: [RUNS_ON.codex] }] },
  // Every member of it runs on another program than the one the dialog starts with.
  { pool: { id: ELSEWHERE, name: 'Claude models' }, policy: { type: 'ordered' }, members: 1,
    fits: [{ provider_id: RUNS_ON.teamAnthropic, model_name: 'claude-sonnet-5', agent_ids: [RUNS_ON.claudeCode] }] },
];

test.beforeEach(async () => {
  await scenario();
  await offerPools(pools);
});

const dialog = (page: Page) => page.getByRole('dialog', { name: 'New thread in Fix login' });

async function openDialog(page: Page): Promise<void> {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/topic/${ACME.fixLogin}`);
  await mainArea(page).getByRole('tab', { name: /^Threads/ }).click();
  await page.getByRole('tabpanel', { name: /^Threads/ }).getByRole('button', { name: 'New thread', exact: true }).click();
  await expect(dialog(page)).toBeVisible();
  await dialog(page).getByRole('button', { name: 'Options', exact: true }).click();
}

test('the Model list offers a pool beside the models, with its policy and how many of its members fit, and leaves out one that fits none', async ({ page }) => {
  await openDialog(page);
  await dialog(page).getByRole('button', { name: /^Model:/ }).click();
  const list = page.getByRole('dialog', { name: 'Model', exact: true });
  const row = list.getByRole('menuitemradio', { name: /^Fast models/ });
  await expect(row).toBeVisible();
  await expect(row).toContainText('Least cost · 2 of 3 fit');
  // The pool whose members run on another program is not offered to this one.
  await expect(list.getByRole('menuitemradio', { name: /^Claude models/ })).toHaveCount(0);
});

test('a pool is found by typing its name and chosen from the list, and the thread made on it keeps the pool', async ({ page }) => {
  await openDialog(page);
  const form = dialog(page);
  await form.getByRole('button', { name: /^Model:/ }).click();
  const list = page.getByRole('dialog', { name: 'Model', exact: true });
  await list.getByPlaceholder('Find a model').fill('fast mod');
  await expect(list.getByRole('menuitemradio')).toHaveCount(1);
  await list.getByRole('menuitemradio', { name: /^Fast models/ }).click();
  // The chip says the pool, and the list ticks it alone.
  await expect(form.getByRole('button', { name: /^Model:/ })).toContainText('Fast models');
  await form.getByRole('button', { name: /^Model:/ }).click();
  await expect(page.getByRole('dialog', { name: 'Model', exact: true }).locator('[role="menuitemradio"][aria-checked="true"]')).toHaveCount(1);
  await expect(page.getByRole('dialog', { name: 'Model', exact: true }).getByRole('menuitemradio', { name: /^Fast models/ })).toHaveAttribute('aria-checked', 'true');
  await page.keyboard.press('Escape');
  await form.getByRole('button', { name: 'Create thread' }).click();
  await expect(page).toHaveURL(/\/thread\//);
  const made = await requestsOf('POST', /\/topics\/[^/]+\/threads$/);
  expect(made).toHaveLength(1);
  const body = made[0]?.body as { binding: { pool_id?: string }; model: string };
  expect(body.binding.pool_id).toBe(FAST);
  // The head of the thread says the pool and the member that serves it.
  await expect(page.getByRole('button', { name: /^Model:/ }).first()).toContainText(/via Fast models: /);
});

test('a thread that is bound to a pool says which pool and which member serves it', async ({ page }) => {
  await boundToPool(ACME.mainThread, FAST);
  await signIn(page, PEOPLE.ada);
  await page.goto(`/thread/${ACME.mainThread}`);
  const chip = page.getByRole('button', { name: /^Model:/ }).first();
  await expect(chip).toContainText(/^.*via Fast models: .+/);
});

/** The Model list of the thread's head, opened as a person opens it. */
async function openHeadList(page: Page) {
  await page.getByRole('button', { name: /^Model:/ }).first().click();
  const list = page.getByRole('dialog', { name: 'Model', exact: true });
  await expect(list.getByRole('menuitemradio', { name: /^GPT-5\.4 Chat/ })).toBeVisible();
  return list;
}

test('a model picked in the thread\'s Model list takes the thread off its pool: no model is ticked while it is on the pool, and the head names the model alone after', async ({ page }) => {
  await boundToPool(ACME.mainThread, FAST);
  await signIn(page, PEOPLE.ada);
  await page.goto(`/thread/${ACME.mainThread}`);
  const chip = page.getByRole('button', { name: /^Model:/ }).first();
  await expect(chip).toContainText(/via Fast models: /);
  const list = await openHeadList(page);
  // The thread stands on the pool, not on the member that serves it now: the list ticks nothing.
  await expect(list.locator('[role="menuitemradio"][aria-checked="true"]')).toHaveCount(0);
  await list.getByRole('menuitemradio', { name: /^GPT-5\.4 Chat/ }).click();
  // The pool is let go of, as a model chosen in the switch dialog lets go of it, and the model is the thread's own.
  await expect(chip).not.toContainText('via Fast models');
  await expect(chip).toContainText('GPT-5.4 Chat');
  const again = await openHeadList(page);
  await expect(again.getByRole('menuitemradio', { name: /^GPT-5\.4 Chat/ })).toHaveAttribute('aria-checked', 'true');
  await expect(again.locator('[role="menuitemradio"][aria-checked="true"]')).toHaveCount(1);
});

/** The switch dialog of the main thread, opened as a person opens it: from the thread's menu. */
async function openSwitch(page: Page) {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/thread/${ACME.mainThread}`);
  await page.locator('[data-thread-more]').waitFor();
  const button = page.getByRole('button', { name: english.change.menu.switch, exact: true });
  if (await button.isVisible()) await button.click();
  else {
    await page.locator('[data-thread-more]').click();
    await page.getByRole('menuitem', { name: english.thread.header.placement, exact: true }).hover();
    await page.getByRole('menuitem', { name: english.change.menu.switch, exact: true }).click();
  }
  const switching = page.getByRole('dialog', { name: english.change.title.switch.replace('{{name}}', 'Main thread'), exact: true });
  await expect(switching).toBeVisible();
  return switching;
}

/** What the plans of the main thread's switches were asked for, as the fake API kept it. */
async function asked(): Promise<ForkRequest[]> {
  const response = await fetch(`http://127.0.0.1:${process.env.ORCH_DOUBLE_PORT ?? '31871'}/__double/change/asks`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ thread: ACME.mainThread }) });
  return await response.json() as ForkRequest[];
}

test('the switch dialog offers the pool beside the models and asks for the pool it is given', async ({ page }) => {
  const switching = await openSwitch(page);
  await switching.getByRole('button', { name: /^Model/ }).first().click();
  const list = page.getByRole('dialog', { name: 'Model', exact: true });
  const row = list.getByRole('menuitemradio', { name: /^Fast models/ });
  await expect(row).toBeVisible();
  await expect(row).toContainText('Least cost · 2 of 3 fit');
  // The pool whose members run on another program than the thread's is not offered.
  await expect(list.getByRole('menuitemradio', { name: /^Claude models/ })).toHaveCount(0);
  await row.click();
  await expect(switching.getByRole('button', { name: /^Model/ }).first()).toContainText('Fast models');
  await expect.poll(async () => (await asked()).some((request) => request.to?.pool_id === FAST)).toBe(true);
  expect((await asked()).find((request) => request.to?.pool_id === FAST)?.to?.model).toBeTruthy();
});

test('a thread bound to a pool shows the pool ticked in the switch dialog, and a model chosen there lets go of it', async ({ page }) => {
  await boundToPool(ACME.mainThread, FAST);
  const switching = await openSwitch(page);
  await switching.getByRole('button', { name: /^Model/ }).first().click();
  const list = page.getByRole('dialog', { name: 'Model', exact: true });
  await expect(list.getByRole('menuitemradio', { name: /^Fast models/ })).toHaveAttribute('aria-checked', 'true');
  // A model of the provider is a switch that names no pool.
  await list.getByRole('menuitemradio').filter({ hasNotText: 'Fast models' }).first().click();
  // The plan is asked for a model and no pool, so the server lets go of the pool: it is a change, not "nothing to change".
  await expect.poll(async () => (await asked()).some((request) => request.to?.model !== undefined && request.to.pool_id === undefined)).toBe(true);
  await expect(switching.getByText('This would change nothing')).toHaveCount(0);
});

test('the usage line of a turn that a pool served names the pool with the member', async ({ page }) => {
  await boundToPool(ACME.mainThread, FAST);
  await signIn(page, PEOPLE.ada);
  const at = new Date().toISOString();
  await emit(ACME.mainThread, {
    items: [agentMessage('a1', 'The pool answered.', { turn: 't1', at, phase: 'final' })],
    turns: [{ ...turn('t1', { ordinal: 1, state: 'completed', inputId: 'in-1', startedAt: at, completedAt: at, tokens: 12_345 }),
      pool: { id: FAST, name: 'Fast models', policy: 'least_cost', provider_id: RUNS_ON.openAiKey, model: 'gpt-5.4-mini' } }],
    thread: { state: 'idle' },
  });
  await page.goto(`/thread/${ACME.mainThread}`);
  await page.locator('[data-turn-figures="t1"]').hover();
  await expect(page.getByRole('tooltip').getByText(/via Fast models: /)).toBeVisible();
});

/** The two screens as a person sees them, at the widths and in the themes of the checks of the screens; the pictures are kept where `ORCH_SHOTS` says. */
for (const [width, height] of [[1440, 900], [400, 860]] as const) {
  for (const scheme of ['light', 'dark'] as const) {
    test(`the Model list with a pool and a thread that is bound to one at ${width}x${height} in the ${scheme} theme`, async ({ page }) => {
      test.skip(process.env.ORCH_SHOTS === undefined, 'the pictures are made only where somebody asks for them');
      await page.setViewportSize({ width, height });
      await page.emulateMedia({ colorScheme: scheme });
      await openDialog(page);
      await dialog(page).getByRole('button', { name: /^Model:/ }).click();
      const list = page.getByRole('dialog', { name: 'Model', exact: true });
      await expect(list.getByRole('menuitemradio', { name: /^Fast models/ })).toBeVisible();
      await page.screenshot({ path: `${process.env.ORCH_SHOTS}/list-${width}x${height}-${scheme}.png` });
      await list.getByRole('menuitemradio', { name: /^Fast models/ }).click();
      await expect(dialog(page).getByRole('button', { name: /^Model:/ })).toContainText('Fast models');
      await page.screenshot({ path: `${process.env.ORCH_SHOTS}/chosen-${width}x${height}-${scheme}.png` });
      await boundToPool(ACME.mainThread, FAST);
      await page.goto(`/thread/${ACME.mainThread}`);
      await expect(page.getByRole('button', { name: /^Model:/ }).first()).toContainText(/via Fast models: /);
      await page.screenshot({ path: `${process.env.ORCH_SHOTS}/head-${width}x${height}-${scheme}.png` });
    });
    test(`the thread's Model list while it is on a pool and its head after a model was picked there at ${width}x${height} in the ${scheme} theme`, async ({ page }) => {
      test.skip(process.env.ORCH_SHOTS === undefined, 'the pictures are made only where somebody asks for them');
      await page.setViewportSize({ width, height });
      await page.emulateMedia({ colorScheme: scheme });
      await boundToPool(ACME.mainThread, FAST);
      await signIn(page, PEOPLE.ada);
      await page.goto(`/thread/${ACME.mainThread}`);
      await expect(page.getByRole('button', { name: /^Model:/ }).first()).toContainText(/via Fast models: /);
      const list = await openHeadList(page);
      await page.screenshot({ path: `${process.env.ORCH_SHOTS}/chip-pool-${width}x${height}-${scheme}.png` });
      await list.getByRole('menuitemradio', { name: /^GPT-5\.4 Chat/ }).click();
      await expect(page.getByRole('button', { name: /^Model:/ }).first()).not.toContainText('via Fast models');
      await page.screenshot({ path: `${process.env.ORCH_SHOTS}/chip-model-${width}x${height}-${scheme}.png` });
    });
    test(`the switch dialog with a pool and the usage line of a turn it served at ${width}x${height} in the ${scheme} theme`, async ({ page }) => {
      test.skip(process.env.ORCH_SHOTS === undefined, 'the pictures are made only where somebody asks for them');
      await page.setViewportSize({ width, height });
      await page.emulateMedia({ colorScheme: scheme });
      const switching = await openSwitch(page);
      await switching.getByRole('button', { name: /^Model/ }).first().click();
      const list = page.getByRole('dialog', { name: 'Model', exact: true });
      await expect(list.getByRole('menuitemradio', { name: /^Fast models/ })).toBeVisible();
      await page.screenshot({ path: `${process.env.ORCH_SHOTS}/switch-list-${width}x${height}-${scheme}.png` });
      await list.getByRole('menuitemradio', { name: /^Fast models/ }).click();
      await expect(switching.getByRole('button', { name: /^Model/ }).first()).toContainText('Fast models');
      await expect(switching.getByRole('button', { name: 'Switch', exact: true })).toBeEnabled();
      await page.screenshot({ path: `${process.env.ORCH_SHOTS}/switch-chosen-${width}x${height}-${scheme}.png` });
      await switching.getByRole('button', { name: 'Cancel' }).click();
      const at = new Date().toISOString();
      await boundToPool(ACME.mainThread, FAST);
      await emit(ACME.mainThread, {
        items: [agentMessage('a1', 'The pool answered.', { turn: 't1', at, phase: 'final' })],
        turns: [{ ...turn('t1', { ordinal: 1, state: 'completed', inputId: 'in-1', startedAt: at, completedAt: at, tokens: 12_345 }),
          pool: { id: FAST, name: 'Fast models', policy: 'least_cost', provider_id: RUNS_ON.openAiKey, model: 'gpt-5.4-mini' } }],
        thread: { state: 'idle' },
      });
      await page.goto(`/thread/${ACME.mainThread}`);
      await page.locator('[data-turn-figures="t1"]').hover();
      await expect(page.getByRole('tooltip').getByText(/via Fast models: /)).toBeVisible();
      await page.screenshot({ path: `${process.env.ORCH_SHOTS}/usage-${width}x${height}-${scheme}.png` });
    });
  }
}
