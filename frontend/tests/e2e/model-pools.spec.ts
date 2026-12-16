/** A model pool in a thread's Model choice: offered beside the providers' models where it has a member the agent can run, chosen by name or from the list, kept by the thread that is made on it, and said in the thread's head. */
import { expect, type Page, test } from '@playwright/test';

import { ACME, PEOPLE, scenario, signIn, mainArea } from './support.ts';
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
  }
}
