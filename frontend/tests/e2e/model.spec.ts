/** What a model can be run with and what a thread runs with: a provider's Models tab with the row editor of a model (its switches off until a manager turns each on, what a thread starts with, a largest context that is refused below the window, groups, the limits that cover it) and a thread's model controls (Speed, Access and Context only where the model has them open, where each comes from, a change of model that drops what the new one lacks, a reader who may not change it), with the slash commands and the footer of a turn. */
import { expect, type Locator, type Page, test } from '@playwright/test';
import { showWorkbenchView } from './workbench-support';

import { id, MADE_AT } from '../doubles/fixtures.ts';
import { SOL_A, SOL_B } from '../doubles/model.ts';
import { ADA, GRACE } from '../doubles/thread-scenes.ts';
import { marker, turn } from '../doubles/thread-rows.ts';
import { bodySent, ACME, configureThread, deny, emit, PEOPLE, playScene, scenario, signIn } from './support.ts';
import { makeCap, writeHistory } from './usage-support.ts';

const DOUBLE = `http://127.0.0.1:${process.env.ORCH_DOUBLE_PORT ?? '31871'}`;
const MAIN = ACME.mainThread;
/** The Codex subscription of the fake API: one model that offers a speed, two access programs and a larger context, none of it switched on. */
const CODEX = id(0x22, 2);
/** The OpenAI key: two models, each in a group of its own. */
const OPENAI = id(0x22, 1);

/** What only the fake API has: a model's entry written anew, a place's switch for access programs, a thread's own choices. */
async function control(path: string, body: unknown = {}): Promise<unknown> {
  const response = await fetch(`${DOUBLE}/__double${path}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  if (!response.ok) throw new Error(`the fake API refused ${path}: ${response.status}`);
  return response.status === 204 ? null : response.json();
}

/** A request made as ada would make it, to read what the fake API holds. */
async function asAda(method: string, path: string): Promise<unknown> {
  const login = await fetch(`${DOUBLE}/api/v1/auth/login`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ login: PEOPLE.ada.login, password: PEOPLE.ada.password }) });
  const { access_token: token } = (await login.json()) as { access_token: string };
  const response = await fetch(`${DOUBLE}/api/v1${path}`, { method, headers: { Authorization: `Bearer ${token}` } });
  return response.json();
}

test.beforeEach(async () => {
  await scenario();
  // Two models whose managers opened more than the usual at the provider the threads run on, and a thread with nothing in it, nothing running,
  // on the one that has all three open.
  await control('/model/entry', { model_name: 'gpt-sol', display_name: 'GPT Sol (A)', parameters: SOL_A });
  await control('/model/entry', { model_name: 'gpt-sol-b', display_name: 'GPT Sol (B)', parameters: SOL_B });
  await control('/model/entry', { model_name: 'gpt-mini', display_name: 'GPT Mini', parameters: { context_window: 200_000 } });
  await emit(MAIN, { thread: { state: 'idle', model: 'gpt-sol', model_display: 'GPT Sol (A)', effort: 'medium' } });
});

test('Parameters uses the same speed, access and context choices and reports what a change of model drops', async ({ page }) => {
  await signIn(page);
  await page.goto(`/thread/${MAIN}`);
  await showWorkbenchView(page, 'Parameters');
  const panel = page.getByTestId('parameters-panel');
  await expect(panel).toBeVisible();
  const current = panel.getByRole('region', { name: 'Current choices', exact: true });
  // The inspector reports the current choices. The message box owns the controls: since ac5282d505 each is a compact control of
  // its own (Speed a switch, Access a list of its programs, the size of the context in the card of the ring beside Send).
  await expect(current.getByText('Change in the message box', { exact: true })).toBeVisible();
  await chip(page, 'Speed', 'Standard').click();
  await expect(chip(page, 'Speed', 'Fast')).toHaveAttribute('aria-pressed', 'true');
  await (await openList(page, 'Access', 'None')).getByRole('menuitemradio', { name: 'Daybreak Blue', exact: true }).click();
  await expect.poll(async () => ((await asAda('GET', `/nodes/${MAIN}/settings`)) as { key: string; own: { value: unknown } | null }[]).find((setting) => setting.key === 'agent.params')?.own?.value).toEqual({ service_tier: 'fast', cyber_access_program: 'Daybreak Blue' });
  const context = await openContext(page);
  await context.getByLabel('Another size, in tokens').fill('300000');
  await expect(context.getByLabel('Another size, in tokens')).toHaveValue('300000');
  await expect(context.getByRole('button', { name: 'Set', exact: true })).toBeEnabled();
  await context.getByLabel('Another size, in tokens').press('Enter');
  await expect(context.locator('[data-runs-with="context"]')).toHaveText('300K · chosen for this thread');
  await page.keyboard.press('Escape');
  await expect(contextCard(page)).toHaveCount(0);
  await expect(current.locator('[data-runs-with="speed"]')).toHaveText('Fast · chosen for this thread');
  await expect(current.locator('[data-runs-with="access"]')).toHaveText('Daybreak Blue · chosen for this thread');
  await expect(current.locator('[data-runs-with="context"]')).toHaveText('300K · chosen for this thread');
  await (await openList(page, 'Model', 'GPT Sol (A)')).getByRole('menuitemradio', { name: 'GPT Mini', exact: true }).click();
  // What the change left behind is a notice of the page now, as the list closes on the choice.
  await expect(leftBehind(page)).toContainText('GPT Mini has no Fast speed switched on');
  await expect(current.getByText('GPT Mini', { exact: true })).toBeVisible();
  for (const name of ['Speed', 'Access', 'Context']) {
    await expect(current.getByRole('heading', { name, exact: true })).toHaveCount(0);
  }
  // No choice is left: the change of model writes the thread's reviewed choices with it, as one guarded change (84f44a06e0).
  await expect.poll(async () => ((await asAda('GET', `/nodes/${MAIN}/settings`)) as { key: string; own: { value: unknown } | null }[]).find((setting) => setting.key === 'agent.params')?.own?.value).toEqual({});
});

// ---------------------------------------------------------------- the provider's Models tab

const editor = (page: Page) => page.getByRole('dialog', { name: 'What this model can be run with here' });

async function openModels(page: Page, provider: string): Promise<void> {
  await signIn(page);
  await page.goto(`/resources/providers/${provider}?tab=models`);
  await expect(page.getByRole('table', { name: 'Models' })).toBeVisible();
}

async function openEditor(page: Page, model: string): Promise<void> {
  await page.getByRole('button', { name: `Actions for ${model}`, exact: true }).click();
  await page.getByRole('menuitem', { name: 'Edit options…' }).click();
  await expect(editor(page)).toBeVisible();
}

test("the editor of a model has its speeds, programs and context off until a manager turns each on, with what the source offered", async ({ page }) => {
  await openModels(page, CODEX);
  // At a glance: nothing is on, and what is on offer says so.
  await expect(page.getByRole('row', { name: /GPT-5\.5 Codex/ })).toContainText('Offered, not switched on: Fast, Daybreak Blue, Daybreak Red, context up to 1M');
  await openEditor(page, 'GPT-5.5 Codex');
  const dialog = editor(page);

  const speeds = dialog.getByRole('group', { name: 'Speeds' });
  const fast = speeds.getByRole('switch', { name: 'Fast', exact: true });
  await expect(fast).not.toBeChecked();
  // The compact switches reveal their source in the tooltip.
  await fast.hover();
  await expect(page.locator('[data-tooltip-content]').filter({ hasText: 'Offered by Codex for this model' })).toBeVisible();
  // What a thread starts with is asked only of what is switched on.
  await expect(speeds.getByRole('combobox', { name: 'Starting speed' })).toHaveCount(0);

  const programs = dialog.getByRole('group', { name: 'Access programs' });
  await expect(programs.getByRole('switch', { name: 'Daybreak Blue' })).not.toBeChecked();
  await expect(programs.getByRole('switch', { name: 'Daybreak Red' })).not.toBeChecked();
  const heading = dialog.getByRole('heading', { name: 'What this model can be run with here', exact: true });
  for (const name of ['Daybreak Blue', 'Daybreak Red']) {
    const program = programs.getByRole('switch', { name, exact: true });
    await heading.click();
    await expect(page.locator('[data-tooltip-content]:visible')).toHaveCount(0);
    await program.hover();
    await expect(page.locator('[data-tooltip-content]').filter({ hasText: 'Offered by this plan' })).toBeVisible();
  }

  const context = dialog.getByRole('group', { name: 'Context' });
  await expect(context.getByLabel('Its own window, in tokens')).toHaveValue('272000');
  // The largest is empty until a manager fills it, with what was offered beside it.
  await expect(context.getByLabel('Largest, in tokens')).toHaveValue('');
  await expect(context.getByText('Up to 1M · offered by Codex for this model')).toBeVisible();
  await expect(context.getByRole('radiogroup', { name: 'Starting context' })).toHaveCount(0);
  await expect(context.getByText('The conversation is shortened before it reaches the context, with room kept for the answer. That point is worked out; nobody sets it.')).toBeVisible();
  await expect(dialog.getByText('Switched on, the people who may use this model here can choose it for their turns.')).toBeVisible();
});

test('what a manager switches on is what the list says and what a thread on the model starts with, and the largest context starts threads with all of it', async ({ page }) => {
  await openModels(page, CODEX);
  await openEditor(page, 'GPT-5.5 Codex');
  const dialog = editor(page);

  const speeds = dialog.getByRole('group', { name: 'Speeds' });
  await speeds.getByRole('switch', { name: 'Fast' }).click();
  await speeds.getByRole('combobox', { name: 'Starting speed' }).click();
  // Standard is where a thread starts unless a manager says otherwise.
  const defaultSpeed = page.getByRole('option', { name: 'Default', exact: true });
  await expect(defaultSpeed).toBeVisible();
  await expect(defaultSpeed).toHaveAccessibleDescription('Standard');
  await page.getByRole('option', { name: 'Fast' }).click();
  await dialog.getByRole('group', { name: 'Access programs' }).getByRole('switch', { name: 'Daybreak Blue' }).click();

  const context = dialog.getByRole('group', { name: 'Context' });
  await context.getByRole('button', { name: 'Use 1M' }).click();
  await expect(context.getByLabel('Largest, in tokens')).toHaveValue('1000000');
  // Threads start with all of it as shipped; the model's own window is the other choice.
  await expect(context.getByRole('radio', { name: 'Full context · 1M', exact: true })).toBeChecked();
  await context.getByRole('radio', { name: 'Model window · 272K', exact: true }).click();
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(page.getByText('GPT-5.5 Codex was saved', { exact: true })).toBeVisible();

  const row = page.getByRole('row', { name: /GPT-5\.5 Codex/ });
  await expect(row).toContainText('Context 272K, up to 1M');
  await expect(row).toContainText('Speeds Fast');
  await expect(row).toContainText('Programs Daybreak Blue');
  await expect(row).toContainText('Offered, not switched on: Daybreak Red');

  // It is the entry that was written: opened again, the editor reads the same.
  await openEditor(page, 'GPT-5.5 Codex');
  const again = editor(page);
  await expect(again.getByRole('group', { name: 'Speeds' }).getByRole('switch', { name: 'Fast' })).toBeChecked();
  await expect(again.getByRole('group', { name: 'Speeds' }).getByRole('combobox', { name: 'Starting speed' })).toContainText('Fast');
  await expect(again.getByRole('group', { name: 'Context' }).getByRole('radio', { name: 'Model window · 272K', exact: true })).toBeChecked();
});

test("a largest context below the model's own window is refused at its field, and so is a start above the largest; what the server refuses is shown at the field it names", async ({ page }) => {
  await openModels(page, CODEX);
  await openEditor(page, 'GPT-5.5 Codex');
  const dialog = editor(page);
  const context = dialog.getByRole('group', { name: 'Context' });

  await context.getByLabel('Largest, in tokens').fill('200000');
  await expect(context.getByText("The largest context cannot be less than the model's own window (272,000).")).toBeVisible();
  // Saving is held until it is mended: the button says so by being blocked.
  await expect(dialog.getByRole('button', { name: 'Save' })).toHaveAttribute('aria-disabled', 'true');
  // A blocked button keeps the keyboard and the pointer, and a press does nothing: it is pressed regardless of its look.
  await dialog.getByRole('button', { name: 'Save' }).click({ force: true });
  await expect(editor(page)).toBeVisible();

  await context.getByLabel('Largest, in tokens').fill('300000');
  await expect(context.getByText(/The largest context cannot be less/)).toHaveCount(0);
  await context.getByRole('radio', { name: 'Custom' }).click();
  await context.getByLabel('Threads start with, in tokens').fill('500000');
  await expect(context.getByText('A thread cannot start with more context than the largest (300,000).')).toBeVisible();
  await context.getByLabel('Threads start with, in tokens').fill('280000');
  await expect(context.getByText(/A thread cannot start with more than/)).toHaveCount(0);

  // What the server refuses is put at the field it names, in its own words.
  await page.route('**/api/v1/providers/*/models/*', async (route) => {
    if (route.request().method() !== 'PATCH') {
      await route.fallback();
      return;
    }
    await route.fulfill({
      status: 400,
      contentType: 'application/problem+json',
      body: JSON.stringify({ type: 'orch:error:request.invalid', code: 'request.invalid', title: 'x', status: 400, detail: 'x', request_id: '', errors: [{ path: 'parameters.default_effort', message: 'an effort a thread starts with is one of the efforts the model lists' }] }),
    });
  });
  await dialog.getByRole('button', { name: 'Save' }).click();
  await expect(dialog.getByRole('group', { name: 'Efforts and images' }).getByText('an effort a thread starts with is one of the efforts the model lists')).toBeVisible();
  await expect(editor(page)).toBeVisible();
});

test("a model's groups are chips: put in by typing, taken from the provider's others, taken out, and counted above the list", async ({ page }) => {
  await openModels(page, OPENAI);
  const strip = page.getByRole('region', { name: 'Groups' });
  await expect(strip.getByText('frontier', { exact: true })).toBeVisible();
  await expect(strip.getByText('small', { exact: true })).toBeVisible();
  await expect(strip.getByText('1 model')).toHaveCount(2);
  await expect(strip.getByRole('button', { name: 'Limit this group…' })).toHaveCount(2);

  await openEditor(page, 'GPT-5.4');
  const groups = editor(page).getByRole('group', { name: 'Groups' });
  const chips = groups.getByRole('list', { name: 'Groups of this model' });
  await expect(chips.getByText('frontier')).toBeVisible();
  // The provider's other groups are offered; one is taken, one is typed, one is taken out.
  await groups.getByRole('group', { name: 'Other groups of this provider' }).getByRole('button', { name: 'small' }).click();
  await expect(chips.getByText('small')).toBeVisible();
  await groups.getByLabel('Put it in a group').fill('Big Group');
  await groups.getByLabel('Put it in a group').press('Enter');
  // The rule as models.fault.groupName says it since 60018ea937 (that commit wrote a different sentence into this case).
  await expect(groups.getByText('A group name has 1 to 40 characters: letters a to z, digits 0 to 9, - and _. It must begin with a letter or a digit.')).toBeVisible();
  await groups.getByLabel('Put it in a group').fill('vision');
  await groups.getByLabel('Put it in a group').press('Enter');
  await expect(chips.getByText('vision')).toBeVisible();
  await groups.getByRole('button', { name: 'Take it out of the group frontier' }).click();
  await expect(chips.getByText('frontier')).toHaveCount(0);
  await editor(page).getByRole('button', { name: 'Save' }).click();
  await expect(page.getByText('GPT-5.4 was saved', { exact: true })).toBeVisible();

  const row = page.getByRole('row').filter({ has: page.getByRole('button', { name: 'Actions for GPT-5.4', exact: true }) });
  await expect(row.getByText('small', { exact: true })).toBeVisible();
  await expect(row.getByText('vision', { exact: true })).toBeVisible();
  // The strip counts what is there now: two models in small, one in vision, and none in frontier.
  await expect(strip.getByText('2 models')).toBeVisible();
  await expect(strip.getByText('frontier', { exact: true })).toHaveCount(0);
});

test('the limits that cover a model are listed by its name, its family and its group, and adding one starts with that model', async ({ page }) => {
  // Fast and the over-272k step count 39 credits today: ((3-2)*5 + 2*0.5 + 0.6*22.5)*2.
  // Forty-five credits warns at 80% while leaving room before the limit is reached.
  await writeHistory(1);
  await makeCap(PEOPLE.ada, { provider_id: CODEX, meter: 'running', amount: '4' });
  await makeCap(PEOPLE.ada, { provider_id: CODEX, meter: 'credits', amount: '45', period: 'month', models: ['@frontier'], warn_percent: 80 });
  await makeCap(PEOPLE.ada, { provider_id: CODEX, meter: 'tokens', amount: '2000000', split: 'each', models: ['gpt-5.5*'] });
  await makeCap(PEOPLE.ada, { provider_id: CODEX, meter: 'running', amount: '1', tiers: ['fast'] });
  await openModels(page, CODEX);
  await openEditor(page, 'GPT-5.5 Codex');
  const limits = editor(page).getByRole('group', { name: 'Limits on this model' });
  const list = limits.getByRole('list', { name: 'Limits on this model' });
  // A cap that names its group and one that names its family; a cap of the whole provider is counted, not listed.
  await expect(list.getByRole('listitem')).toHaveCount(2);
  const group = list.getByRole('listitem').filter({ hasText: 'the frontier group' });
  await expect(group.getByText('Everyone together', { exact: true })).toBeVisible();
  await expect(group.getByText('45 credits a month', { exact: true })).toBeVisible();
  await expect(group).toContainText('39 of 45');
  await expect(group).toContainText('Near its limit');
  const family = list.getByRole('listitem').filter({ hasText: 'gpt-5.5*' });
  await expect(family.getByText('Each person', { exact: true })).toBeVisible();
  await expect(family.getByText('2,000,000 tokens a day', { exact: true })).toBeVisible();
  await expect(limits.getByText('2 limits on the whole provider cover it as well.')).toBeVisible();
  await limits.getByRole('button', { name: 'Add a limit…' }).click();
  const add = page.getByRole('dialog', { name: 'Add a limit', exact: true });
  await expect(add).toBeVisible();
  await expect(add.getByRole('button', { name: 'Remove gpt-5.5-codex', exact: true })).toBeVisible();
  await add.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(add).toHaveCount(0);
});

test('a suggestion that lists a faster speed, a program and a larger context is added with all of it switched on', async ({ page }) => {
  await control('/resources/model-observation', {
    provider_id: CODEX,
    at: MADE_AT,
    models: [{
      model_name: 'gpt-6-sol',
      display_name: 'GPT-6 Sol (A)',
      listed: true,
      parameters: {
        context_window: 272_000,
        context_max: 1_000_000,
        service_tiers: [{ id: 'fast', label: 'Fast' }],
        access_programs: ['Daybreak Blue'],
      },
    }],
  });
  await openModels(page, CODEX);
  const suggestion = page.getByRole('checkbox', { name: /GPT-6 Sol \(A\)/ });
  await expect(suggestion).toBeVisible();
  await expect(page.getByText('Offers: Fast, Daybreak Blue, context up to 1M')).toBeVisible();
  await suggestion.check();
  await page.getByRole('button', { name: 'Add selected' }).click();
  await expect(page.getByText('1 model was added', { exact: true })).toBeVisible();

  // Adding a model switches on what it offers, as the organization's settings ship.
  const row = page.getByRole('row', { name: /GPT-6 Sol \(A\)/ });
  await expect(row).toContainText('Context 272K, up to 1M');
  await expect(row).toContainText('Speeds Fast');
  await expect(row).toContainText('Programs Daybreak Blue');
  await expect(row).not.toContainText('Offered, not switched on');
  await openEditor(page, 'GPT-6 Sol (A)');
  await expect(editor(page).getByRole('switch', { name: 'Fast' })).toBeChecked();
  await expect(editor(page).getByRole('switch', { name: 'Daybreak Blue' })).toBeChecked();
  await expect(editor(page).getByLabel('Largest, in tokens')).toHaveValue('1000000');
});

test('the editor is worked by the keyboard alone: opened from a row, a switch turned on, what a thread starts with chosen, saved', async ({ page }) => {
  await openModels(page, CODEX);
  const menu = page.getByRole('button', { name: 'Actions for GPT-5.5 Codex', exact: true });
  await menu.focus();
  await page.keyboard.press('Enter');
  await page.keyboard.press('Enter');
  const dialog = editor(page);
  await expect(dialog).toBeVisible();

  // To the Fast switch by Tab, and turned on with Space.
  const fast = dialog.getByRole('switch', { name: 'Fast' });
  for (let step = 0; step < 20 && !(await fast.evaluate((element) => element === document.activeElement)); step += 1) await page.keyboard.press('Tab');
  await expect(fast).toBeFocused();
  await page.keyboard.press('Space');
  await expect(fast).toBeChecked();
  // What a thread starts with is the next stop, and is chosen with the arrow keys.
  await page.keyboard.press('Tab');
  const starts = dialog.getByRole('group', { name: 'Speeds' }).getByRole('combobox', { name: 'Starting speed' });
  await expect(starts).toBeFocused();
  await page.keyboard.press('Enter');
  // The list is open with the current choice under the focus before the arrow moves on: a press made earlier moves nothing.
  await expect(page.getByRole('listbox')).toBeVisible();
  await expect(page.getByRole('option', { name: /^Default/ })).toBeFocused();
  await page.keyboard.press('ArrowDown');
  // The next choice is under the focus before Enter chooses it, as a person sees it.
  await expect(page.getByRole('option', { name: /^Fast/ })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(starts).toContainText('Fast');
  // On to the last button of the dialog, which saves.
  const save = dialog.getByRole('button', { name: 'Save' });
  for (let step = 0; step < 80 && !(await save.evaluate((element) => element === document.activeElement)); step += 1) await page.keyboard.press('Tab');
  await expect(save).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(page.getByText('GPT-5.5 Codex was saved', { exact: true })).toBeVisible();
  await expect(page.getByRole('row', { name: /GPT-5\.5 Codex/ })).toContainText('Speeds Fast');
});

test('a Down and an Enter that reach the page together choose the option the Down moved to, not the one the list had', async ({ page }) => {
  await openModels(page, CODEX);
  await openEditor(page, 'GPT-5.5 Codex');
  const dialog = editor(page);
  await dialog.getByRole('switch', { name: 'Fast' }).click();
  await expect(dialog.getByRole('switch', { name: 'Fast' })).toBeChecked();
  const starts = dialog.getByRole('group', { name: 'Speeds' }).getByRole('combobox', { name: 'Starting speed' });
  await starts.focus();
  await page.keyboard.press('Enter');
  await expect(page.getByRole('option', { name: /^Default/ })).toBeFocused();
  // A page that was busy while the person pressed both keys takes them in one task.
  await page.evaluate(() => {
    // Each key goes to whatever holds the focus when it comes, as a pressed key does.
    for (const key of ['ArrowDown', 'Enter']) document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
  });
  await expect(starts).toContainText('Fast');
  await expect(page.getByRole('listbox')).toHaveCount(0);
  await expect(starts).toBeFocused();
});

// ---------------------------------------------------------------- the thread's model controls

/**
 * What a thread runs with is chosen beside its message box. The one "Model and effort" control with Speed, Access and Context
 * inside became separate compact controls (ac5282d505, 1c90ec1066; owner C1223, C1224, C1228): Model and Effort each open a list
 * of their own; Speed is a switch where the model has one speed beside Standard (its list opens by /speed); Access opens the list
 * of its programs; the size of the context is chosen in the card of the ring beside Send. Each control is named by what it
 * chooses and its value ("Speed: Fast"), and says where the value comes from as its description ("Fast · chosen for this thread").
 */
const controls = (page: Page) => page.locator('[data-screen="thread"]').getByRole('group', { name: 'Message controls', exact: true });
/** A control of the row, by what it chooses and, where given, the value it shows. */
const chip = (page: Page, what: string, value?: string) =>
  controls(page).getByRole('button', value === undefined ? { name: new RegExp(`^${what}: `) } : { name: `${what}: ${value}`, exact: true });
/** The list a control opens, named by what it chooses. */
const pickList = (page: Page, what: string) => page.getByRole('dialog', { name: what, exact: true }).filter({ has: page.getByRole('menu', { name: what, exact: true }) });
/** The ring beside Send, whose card holds the choice of the context's size. */
const ring = (page: Page) => controls(page).locator('[data-composer-control="context"]').getByRole('button');
const contextCard = (page: Page) => page.getByRole('dialog', { name: 'What fills the context', exact: true });
/** What a change of model leaves behind, said in a notice of the page. */
const leftBehind = (page: Page) => page.getByRole('region', { name: /^Notifications/ }).getByRole('listitem').filter({ hasText: 'Left behind with the change of model' });

async function openThread(page: Page, person: { login: string; password: string } = PEOPLE.ada): Promise<void> {
  await signIn(page, person);
  await page.goto(`/thread/${MAIN}`);
}

/** Opens the list of a control that shows `value`. */
async function openList(page: Page, what: string, value: string): Promise<Locator> {
  await chip(page, what, value).click();
  await expect(pickList(page, what)).toBeVisible();
  return pickList(page, what);
}

/** Opens the card of the ring and gives its choice of the context. */
async function openContext(page: Page): Promise<Locator> {
  await ring(page).click();
  const context = contextCard(page).getByRole('region', { name: 'Context', exact: true });
  await expect(context).toBeVisible();
  return context;
}

/**
 * Closes an open list, or the card of the ring, by Escape. The tooltip of a control under the pointer is a layer in front of the
 * list and takes an Escape of its own first, as Escape closes the frontmost layer; so the pointer leaves and Escape is pressed
 * until what was open is closed.
 */
async function closeByEscape(page: Page, open: Locator): Promise<void> {
  await page.mouse.move(0, 0);
  await expect(async () => {
    await page.keyboard.press('Escape');
    await expect(open).toHaveCount(0, { timeout: 1_000 });
  }).toPass();
}

/** The thread's parameters and own choices are read: the model in force can be changed from its list. Leaves the list closed. */
async function readyToChoose(page: Page, model: string): Promise<void> {
  await expect((await openList(page, 'Model', model)).getByRole('menuitemradio', { name: model, exact: true, checked: true })).toBeEnabled();
  await closeByEscape(page, pickList(page, 'Model'));
}

/** Each option of a list spans it, with no pill around it: no border, no ground of its own, and the check only on the chosen one. */
async function expectPlainRows(menu: Locator): Promise<void> {
  const rows = menu.getByRole('menuitemradio');
  const box = await menu.evaluate((element) => ({ x: element.getBoundingClientRect().left, width: element.clientWidth }));
  for (const row of await rows.all()) {
    const bounds = await row.boundingBox(); if (bounds === null) throw new Error('A model or effort option has no rendered bounds');
    expect(Math.abs(bounds.x - box.x)).toBeLessThanOrEqual(1);
    expect(Math.abs(bounds.width - box.width)).toBeLessThanOrEqual(1);
    await expect(row.locator('..')).toHaveAttribute('data-choice-layout', 'picker');
    await expect(row).not.toHaveAttribute('aria-pressed');
    for (const edge of ['top', 'right', 'bottom', 'left']) await expect(row).toHaveCSS(`border-${edge}-color`, 'rgba(0, 0, 0, 0)');
    await expect(row).toHaveCSS('background-color', 'rgba(0, 0, 0, 0)');
    await expect(row.locator('svg.lucide-check')).toHaveCount(await row.getAttribute('aria-checked') === 'true' ? 1 : 0);
  }
}

for (const width of [400, 1440]) {
  test(`model and effort options fill the list without pill borders at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 900 });
    await openThread(page);
    // The model and its effort are two lists now, each of plain rows.
    const models = await openList(page, 'Model', 'GPT Sol (A)');
    const menu = models.getByRole('menu', { name: 'Model', exact: true });
    const chosenModel = menu.getByRole('menuitemradio', { name: 'GPT Sol (A)', exact: true, checked: true });
    await expect(chosenModel).toBeEnabled();
    await page.mouse.move(0, 0); await models.getByRole('textbox', { name: 'Find a model', exact: true }).focus();
    await expect(chosenModel.locator('xpath=ancestor::li[1]')).toHaveCSS('background-color', 'rgba(0, 0, 0, 0)');
    expect(await menu.getByRole('menuitemradio').count()).toBeGreaterThanOrEqual(4);
    await expectPlainRows(menu);
    await expect(chosenModel.locator('[data-choice-name]')).toHaveText('GPT Sol (A)');
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
    // Every model is reachable through one viewport: the list scrolls by itself (PickList, "its own scroll"), inside a card that does not.
    const scrollAreas = await menu.evaluate((list) => {
      const popup = list.closest('[role="dialog"]');
      const areas: string[] = [];
      for (let element: Element | null = list; element !== null; element = element.parentElement) {
        const { overflowY } = getComputedStyle(element);
        if ((overflowY === 'auto' || overflowY === 'scroll') && element.scrollHeight > element.clientHeight) {
          areas.push(element === list ? 'list' : element === popup ? 'card' : element.tagName);
        }
        if (element === popup) break;
      }
      return areas;
    });
    expect(scrollAreas).toEqual(['list']);
    const last = menu.getByRole('menuitemradio').last();
    await last.scrollIntoViewIfNeeded();
    await expect(last).toBeInViewport();
    await closeByEscape(page, pickList(page, 'Model'));

    const efforts = (await openList(page, 'Effort', 'Medium')).getByRole('menu', { name: 'Effort', exact: true });
    const chosenEffort = efforts.getByRole('menuitemradio', { name: 'Medium', exact: true, checked: true });
    await expect(chosenEffort).toBeVisible();
    await expect(efforts.getByRole('menuitemradio')).toHaveCount(3);
    // The list opens with the focus on the effort in force, which the keyboard's highlight marks; a row at rest has no ground.
    await page.mouse.move(0, 0);
    await expect(chosenEffort).toBeFocused();
    await chosenEffort.evaluate((element) => { (element as HTMLElement).blur(); });
    await expect(chosenEffort).toBeVisible();
    await expectPlainRows(efforts);
    await expect(chosenEffort.locator('[data-choice-name]')).toHaveText('Medium');
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(width);
  });
}

test('a model picker without effort choices has one Model question and no absent control’s help', async ({ page }) => {
  const models = (await asAda('GET', `/providers/${OPENAI}/models`) as { items: { model_name: string }[] }).items;
  for (const { model_name } of models) {
    await control('/model/entry', { provider_id: OPENAI, model_name, parameters: { context_window: 200_000, efforts: [] } });
  }
  await openThread(page);
  const picker = await openList(page, 'Model', 'GPT Sol (A)');
  await expect(picker.getByRole('menuitemradio', { name: 'GPT Sol (A)', exact: true, checked: true })).toBeEnabled();
  // No effort is asked: there is no Effort control beside the model, and the model's list asks of the model alone.
  await expect(chip(page, 'Effort')).toHaveCount(0);
  await expect(picker.locator('[data-help-article="resources"][data-help-heading="providers-and-models"]')).toHaveCount(1);
  await expect(picker.getByRole('button', { name: 'Help: Effort', exact: true })).toHaveCount(0);
  await expect(picker.getByRole('button', { name: 'Help: Agent parameters', exact: true })).toHaveCount(0);
  await picker.getByRole('button', { name: 'Help: Model', exact: true }).click();
  // The explanation is a card named as the list is; it is the one without the models.
  const explanation = page.getByRole('dialog', { name: 'Model', exact: true }).filter({ hasNot: page.getByRole('menu') });
  await expect(explanation.getByRole('button', { name: 'Open Model entry', exact: true })).toBeVisible();
  await expect(explanation.getByRole('button', { name: 'Open Effort entry', exact: true })).toHaveCount(0);
});

test('the real Parameters panel keeps one approvals guide beside its approval control', async ({ page }) => {
  await openThread(page);
  await showWorkbenchView(page, 'Parameters');
  const panel = page.getByTestId('parameters-panel');
  await expect(panel.getByRole('button', { name: 'How approvals work', exact: true })).toBeVisible();
  await expect(panel.locator('[data-help-article="how-approvals-work"]')).toHaveCount(1);
  await expect(panel.getByRole('button', { name: 'Help: Approval mode', exact: true })).toHaveCount(0);
  await expect(panel.getByRole('button', { name: 'Help: Allowed approval modes', exact: true })).toHaveCount(0);
  await panel.getByRole('button', { name: 'How approvals work', exact: true }).click();
  const source = page.waitForRequest((request) => request.method() === 'GET' && new URL(request.url()).pathname.endsWith(`/nodes/${MAIN}/settings`));
  await page.getByRole('button', { name: 'Open Approval mode entry', exact: true }).click();
  await source;
  await expect(page.getByRole('heading', { name: 'Approval mode', exact: true })).toBeVisible();
});

/** What a page notes of a switch to a model that another page made: when the thread's frame naming the model reached it, and when its model control showed the model. */
interface SwitchSeen { frame: number | null; shown: number | null }

/**
 * Watches from inside the page, as the page's own clock reads it, so that nothing the test does to find an element, and nothing the
 * first page does, is counted: the frame of the thread that names the model arrives (the socket's message), and the list of the
 * Model control, open on it, shows that model checked. It runs before the page opens.
 */
function watchSwitchTo({ feed, model, name }: { feed: string; model: string; name: string }): void {
  const seen: SwitchSeen = { frame: null, shown: null };
  (window as unknown as { __switchSeen: SwitchSeen }).__switchSeen = seen;
  const now = () => performance.timeOrigin + performance.now();
  const Native = window.WebSocket;
  const Watching = function (this: unknown, ...args: ConstructorParameters<typeof WebSocket>) {
    const socket = new Native(...args);
    socket.addEventListener('message', (event) => {
      if (seen.frame !== null || typeof event.data !== 'string' || !event.data.includes(model)) return;
      try {
        const frame = JSON.parse(event.data) as { feed?: string; data?: { thread?: { model?: string } } };
        if (frame.feed === feed && frame.data?.thread?.model === model) seen.frame = now();
      } catch { /* a frame that is not JSON is not the one */ }
    });
    return socket;
  } as unknown as typeof WebSocket;
  Watching.prototype = Native.prototype;
  for (const key of ['CONNECTING', 'OPEN', 'CLOSING', 'CLOSED'] as const) Object.defineProperty(Watching, key, { value: Native[key] });
  window.WebSocket = Watching;
  const look = () => {
    if (seen.frame === null || seen.shown !== null) return;
    const row = Array.from(document.querySelectorAll('[role="menuitemradio"][aria-checked="true"]')).find((element) => element.textContent.startsWith(name));
    if (row !== undefined) seen.shown = now();
  };
  new MutationObserver(look).observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
}

for (const hadTurns of [false, true]) {
  test(`a model switch reaches another open page within a second ${hadTurns ? 'after a turn' : 'before the first turn'}`, async ({ page, context }) => {
    await context.addInitScript(watchSwitchTo, { feed: `thread:${MAIN}`, model: 'gpt-mini', name: 'GPT Mini' });
    await configureThread(MAIN, { reset: true });
    await emit(MAIN, { thread: { state: 'idle', model: 'gpt-sol', model_display: 'GPT Sol (A)', effort: 'medium' }, ...(hadTurns ? { turns: [turn('earlier', { ordinal: 1, state: 'completed', inputId: 'earlier-input' })] } : {}) });
    const before = await asAda('GET', `/threads/${MAIN}/sync`) as { turns: unknown[] };
    expect(before.turns).toHaveLength(hadTurns ? 1 : 0);
    await openThread(page);
    const other = await context.newPage();
    await other.goto(`/thread/${MAIN}`);
    let settingsReads = 0;
    other.on('request', (request) => { if (request.method() === 'GET' && new URL(request.url()).pathname.endsWith(`/nodes/${MAIN}/settings`)) settingsReads += 1; });
    const otherList = await openList(other, 'Model', 'GPT Sol (A)');
    await expect(otherList.getByRole('menuitemradio', { name: /^GPT Sol \(A\)/, checked: true })).toBeEnabled();
    const reads = settingsReads;
    const models = await openList(page, 'Model', 'GPT Sol (A)');
    const changed = page.waitForRequest((request) => request.method() === 'PUT' && new URL(request.url()).pathname.endsWith(`/nodes/${MAIN}/settings/agent.model`));
    await models.getByRole('menuitemradio', { name: /^GPT Mini/ }).click();
    const body: unknown = (await bodySent(await changed));
    expect(body).toMatchObject({ value: 'gpt-mini', expected_revision: 0 });
    // The promise is the other page's: from the frame that tells it to the model on its screen, one second. What the first page does
    // before the frame, and what the test does to look, is not in it, and the page is not asked while it works.
    await other.waitForFunction(() => (window as unknown as { __switchSeen: SwitchSeen }).__switchSeen.shown !== null, undefined, { timeout: 15_000 });
    const seen = await other.evaluate(() => (window as unknown as { __switchSeen: SwitchSeen }).__switchSeen);
    if (seen.frame === null || seen.shown === null) throw new Error('The other page did not note the frame and the model it showed');
    const seconds = seen.shown - seen.frame;
    test.info().annotations.push({ type: 'frame to screen', description: `${Math.round(seconds)} ms` });
    expect(seconds, `the model reached the other page ${Math.round(seconds)} ms after its frame`).toBeLessThanOrEqual(1_000);
    await expect(otherList.getByRole('menuitemradio', { name: /^GPT Mini/, checked: true })).toBeVisible();
    expect(settingsReads).toBeGreaterThan(reads);
    await expect(chip(other, 'Model', 'GPT Mini')).toHaveCount(1);
    await other.close();
  });
}

test("Speed, Access and Context are absent for a model whose provider enabled none of them, and there once a manager has", async ({ page }) => {
  await emit(MAIN, { thread: { model: 'gpt-mini', model_display: 'GPT Mini', effort: null } });
  await openThread(page);
  await readyToChoose(page, 'GPT Mini');
  await expect(chip(page, 'Speed')).toHaveCount(0);
  await expect(chip(page, 'Access')).toHaveCount(0);
  await ring(page).click();
  await expect(contextCard(page)).toBeVisible();
  await expect(contextCard(page).getByRole('region', { name: 'Context' })).toHaveCount(0);
  await closeByEscape(page, contextCard(page));

  // A manager of the provider switches a speed on for this model: no thread is made fast by it, it is there as a choice.
  await control('/model/entry', { model_name: 'gpt-mini', display_name: '', parameters: { service_tiers: [{ id: 'fast', label: 'Fast' }], context_window: 200_000 } });
  await page.reload();
  // The switch of the speed is off: it reads Standard, as this model starts, and pressing it would choose Fast.
  const speed = chip(page, 'Speed', 'Standard');
  await expect(speed).toHaveAttribute('aria-pressed', 'false');
  await expect(speed).toHaveAccessibleDescription('Standard · as this model starts');
  await expect(speed).toBeEnabled();
  await ring(page).click();
  await expect(contextCard(page)).toBeVisible();
  await expect(contextCard(page).getByRole('region', { name: 'Context' })).toHaveCount(0);
  await closeByEscape(page, contextCard(page));
  // The model alone, with no effort, no speed but Standard and no context of its own.
  await expect(chip(page, 'Model', 'GPT Mini')).toHaveCount(1);
  await expect(chip(page, 'Effort')).toHaveCount(0);
});

test('the control opens on what the model starts with, and says where each comes from', async ({ page }) => {
  await emit(MAIN, { thread: { model: 'gpt-sol-b', model_display: 'GPT Sol (B)', effort: 'low' } });
  await openThread(page);
  // The model's managers made Fast and a context of 200K what a thread on it starts with.
  await expect(chip(page, 'Model', 'GPT Sol (B)')).toHaveCount(1);
  await expect(chip(page, 'Effort', 'Low')).toHaveCount(1);
  const speed = chip(page, 'Speed', 'Fast');
  await expect(speed).toHaveAttribute('aria-pressed', 'true');
  // It says where Fast comes from: the start that the model's managers chose (once the sentence of the card,
  // "Threads on this model start with Fast, as its managers chose.").
  await expect(speed).toHaveAccessibleDescription('Fast · as this model starts');
  // A model's starting choice leaves the other available speeds selectable: the switch can be pressed back to Standard.
  await expect(speed).toBeEnabled();
  const context = await openContext(page);
  await expect(context.locator('[data-runs-with="context"]')).toHaveText('200K · as this model starts');
  await expect(context.getByRole('radio', { name: '200K' })).toBeChecked();
  await closeByEscape(page, contextCard(page));
  // This model has no access program open.
  await readyToChoose(page, 'GPT Sol (B)');
  await expect(chip(page, 'Access')).toHaveCount(0);
});

test('a speed, an access program and a context are chosen for the thread, each saying who chose it, and the control shows what the thread runs with', async ({ page }) => {
  await openThread(page);
  await expect(chip(page, 'Model', 'GPT Sol (A)')).toHaveCount(1);
  await expect(chip(page, 'Effort', 'Medium')).toHaveCount(1);
  // What the model starts with: the ordinary speed, no program, all of the largest context. Fast is a choice and no more.
  const speed = chip(page, 'Speed', 'Standard');
  await expect(speed).toHaveAccessibleDescription('Standard · as this model starts');
  await expect(controls(page).getByText('Takes effect from the next turn.')).not.toBeVisible();
  await expect(chip(page, 'Access', 'None')).toHaveAccessibleDescription('None · as this model starts');
  const context = await openContext(page);
  await expect(context.locator('[data-runs-with="context"]')).toHaveText('1M · as this model starts');
  await expect(context.getByText('Takes effect in a new session.')).not.toBeVisible();
  // Where the conversation is shortened is in the adapter's words, and nobody sets it.
  await expect(context.getByText(/Codex shortens the conversation before it reaches that size/)).toBeVisible();
  await closeByEscape(page, contextCard(page));

  await speed.click();
  await expect(chip(page, 'Speed', 'Fast')).toHaveAccessibleDescription('Fast · chosen for this thread');

  await (await openList(page, 'Access', 'None')).getByRole('menuitemradio', { name: 'Daybreak Blue', exact: true }).click();
  await expect(chip(page, 'Access', 'Daybreak Blue')).toHaveAccessibleDescription('Daybreak Blue · chosen for this thread');

  const sizes = await openContext(page);
  await sizes.getByRole('radio', { name: /^400K/ }).click();
  await expect(sizes.locator('[data-runs-with="context"]')).toHaveText('400K · chosen for this thread');
  // Another number is chosen in its own field, within what the model opens.
  await sizes.getByLabel('Another size, in tokens').fill('1000');
  await sizes.getByLabel('Another size, in tokens').press('Enter');
  await expect(sizes.getByText('At least 32K.')).toBeVisible();
  await sizes.getByLabel('Another size, in tokens').fill('2000000');
  await sizes.getByLabel('Another size, in tokens').press('Enter');
  await expect(sizes.getByText('At most 1M, the largest open for this model.')).toBeVisible();
  await sizes.getByLabel('Another size, in tokens').fill('750k');
  await sizes.getByLabel('Another size, in tokens').fill('750000');
  await sizes.getByLabel('Another size, in tokens').press('Enter');
  await expect(sizes.locator('[data-runs-with="context"]')).toHaveText('750K · chosen for this thread');
  await closeByEscape(page, contextCard(page));
  // The controls show what the thread runs with: GPT Sol (A) at Medium, Fast, with Daybreak Blue, and 750K in the ring's card.
  await expect(chip(page, 'Model', 'GPT Sol (A)')).toHaveCount(1);
  await expect(chip(page, 'Effort', 'Medium')).toHaveCount(1);
  await expect(chip(page, 'Speed', 'Fast')).toHaveCount(1);
  await expect(chip(page, 'Access', 'Daybreak Blue')).toHaveCount(1);

  // What was chosen is the thread's own, written as one object. Choosing Standard again is a choice of the thread as well:
  // since 6a31e1740e ("Keep explicit Standard and None choices over inherited values") it is kept, never taken back to the start.
  await expect.poll(async () => ((await asAda('GET', `/nodes/${MAIN}/settings`)) as { key: string; own: { value: unknown } | null }[]).find((setting) => setting.key === 'agent.params')?.own?.value).toEqual({ service_tier: 'fast', cyber_access_program: 'Daybreak Blue', context: 750_000 });
  await chip(page, 'Speed', 'Fast').click();
  await expect(chip(page, 'Speed', 'Standard')).toHaveAccessibleDescription('Standard · chosen for this thread');
  await expect.poll(async () => ((await asAda('GET', `/nodes/${MAIN}/settings`)) as { key: string; own: { value: unknown } | null }[]).find((setting) => setting.key === 'agent.params')?.own?.value).toEqual({ service_tier: null, cyber_access_program: 'Daybreak Blue', context: 750_000 });
});

test('the speed switch, pointed at, says what Fast is', async ({ page }) => {
  await openThread(page);
  // The switch is what chooses Fast: pointed at, it says what Fast is (the line that Parameters still gives each speed).
  await chip(page, 'Speed', 'Standard').hover();
  await expect(page.locator('[data-tooltip-content]').filter({ hasText: 'Fast: quicker answers, counted at twice the rate here' })).toBeVisible();
});

test('a context that crosses a step of the rate says so', async ({ page }) => {
  await openThread(page);
  const context = await openContext(page);
  // Not shown beside the sizes: the words are each size's hidden accessible description, which hover or focus shows.
  await expect(context.getByText('Prompts above 272K are counted at a higher rate.', { exact: true }).filter({ visible: true })).toHaveCount(0);
  const high = context.getByRole('radio', { name: '1M · higher rate', exact: true });
  await high.hover();
  await expect(page.getByRole('tooltip')).toHaveText('Prompts above 272K are counted at a higher rate.');
  await expect(high).toHaveAccessibleDescription('Prompts above 272K are counted at a higher rate.');
  await expect(context.locator('[data-choice-selected-description]')).toHaveCount(0);
  await expect(context.getByRole('radio', { name: '272K', exact: true })).toBeVisible();
  await context.getByRole('radio', { name: '272K', exact: true }).click();
  await expect(context.locator('[data-runs-with="context"]')).toHaveText('272K · chosen for this thread');
  await expect(context.getByRole('radio', { name: '272K', exact: true })).toBeChecked();
  // Chosen, the model's own window is still one that crosses nothing: the line is about what is on offer, and stays with the larger sizes.
  await expect(context.getByRole('radio', { name: '1M · higher rate', exact: true })).toHaveAccessibleDescription('Prompts above 272K are counted at a higher rate.');
  await expect(context.getByRole('radio', { name: '272K', exact: true })).not.toHaveAccessibleDescription(/higher rate/);
  await closeByEscape(page, contextCard(page));
  await expect(chip(page, 'Model', 'GPT Sol (A)')).toHaveCount(1);
  await expect(chip(page, 'Effort', 'Medium')).toHaveCount(1);
});

test('Access is absent where the place has not switched access programs on', async ({ page }) => {
  await control('/model/feature', { feature: 'codex.cyber_access', on: false });
  await openThread(page);
  await expect(chip(page, 'Speed', 'Standard')).toBeVisible();
  await openContext(page);
  await closeByEscape(page, contextCard(page));
  await readyToChoose(page, 'GPT Sol (A)');
  await expect(chip(page, 'Access')).toHaveCount(0);
  await control('/model/feature', { feature: 'codex.cyber_access', on: true });
  await page.reload();
  await expect(chip(page, 'Access', 'None')).toBeVisible();
});

test("a change of model drops a choice that the new model does not have, with a line saying so, and keeps one that fits", async ({ page }) => {
  await control('/thread/set', { thread: MAIN, params: { service_tier: 'fast', cyber_access_program: 'Daybreak Blue', context: 300_000 } });
  await openThread(page);
  await expect(chip(page, 'Model', 'GPT Sol (A)')).toHaveCount(1);
  await expect(chip(page, 'Effort', 'Medium')).toHaveCount(1);
  await expect(chip(page, 'Speed', 'Fast')).toHaveCount(1);
  await expect(chip(page, 'Access', 'Daybreak Blue')).toHaveCount(1);
  await expect((await openContext(page)).locator('[data-runs-with="context"]')).toHaveText(/^300K · /);
  await closeByEscape(page, contextCard(page));

  // GPT Sol (B) opens Fast and up to 400K, and no program: the program goes, and the context of 300K fits.
  await (await openList(page, 'Model', 'GPT Sol (A)')).getByRole('menuitemradio', { name: /^GPT Sol \(B\)/ }).click();
  const notice = leftBehind(page).filter({ hasText: 'GPT Sol (B)' });
  await expect(notice).toBeVisible();
  await expect(notice).toContainText('GPT Sol (B) has not switched Daybreak Blue on, so this thread uses no access program.');
  await expect(notice).not.toContainText('Fast');
  await expect(notice).not.toContainText('300K');
  await expect(chip(page, 'Model', 'GPT Sol (B)')).toHaveCount(1);
  // GPT Sol (B) has no Medium: a model is chosen with the effort in force where it takes it, else its start, else the first it lists
  // (effortAfterSwitch, ac5282d505, since the effort is no longer chosen in the same list as the model).
  await expect(chip(page, 'Effort', 'Low')).toHaveCount(1);
  await expect(chip(page, 'Speed', 'Fast')).toHaveCount(1);
  await expect(chip(page, 'Access')).toHaveCount(0);
  await expect((await openContext(page)).locator('[data-runs-with="context"]')).toHaveText(/^300K · /);
  await closeByEscape(page, contextCard(page));
  await expect.poll(async () => ((await asAda('GET', `/nodes/${MAIN}/settings`)) as { key: string; own: { value: unknown } | null }[]).find((setting) => setting.key === 'agent.params')?.own?.value).toEqual({ service_tier: 'fast', context: 300_000 });

  // GPT Mini opens nothing: every choice goes, and the thread runs with what that model starts with.
  await (await openList(page, 'Model', 'GPT Sol (B)')).getByRole('menuitemradio', { name: /^GPT Mini/ }).click();
  const dropped = leftBehind(page).filter({ hasText: 'GPT Mini' });
  await expect(dropped).toContainText('GPT Mini has no Fast speed switched on, so this thread runs at Standard.');
  await expect(dropped).toContainText('GPT Mini does not open a context of 300K, so this thread works with its own window.');
  await expect(chip(page, 'Model', 'GPT Mini')).toHaveCount(1);
  await expect(chip(page, 'Speed')).toHaveCount(0);
  // No choice is left: the change of model writes the thread's reviewed choices with it, as one guarded change (84f44a06e0).
  await expect.poll(async () => ((await asAda('GET', `/nodes/${MAIN}/settings`)) as { key: string; own: { value: unknown } | null }[]).find((setting) => setting.key === 'agent.params')?.own?.value).toEqual({});
});

test("a choice is credited to whoever made it, as the history of the thread says", async ({ page }) => {
  await control('/thread/set', { thread: MAIN, params: { service_tier: 'fast' } });
  await emit(MAIN, {
    items: [marker('m-speed', { marker: 'setting_changed', data: { by: GRACE, from: {}, key: 'agent.params', label: 'Speed', to: { service_tier: 'fast' } } })],
  });
  await openThread(page);
  // The switch of the speed says where what it runs with comes from: here, from whoever chose it.
  await expect(chip(page, 'Speed', 'Fast')).toHaveAccessibleDescription('Fast · chosen by Grace Hopper');
  // Somebody else changes it while the page is open: the lines of the history say so, and the control reads again.
  await control('/thread/set', { thread: MAIN, params: {} });
  await emit(MAIN, {
    items: [marker('m-speed-2', { marker: 'setting_changed', data: { by: ADA, from: { service_tier: 'fast' }, key: 'agent.params', label: 'Speed', to: {} } })],
  });
  await expect(chip(page, 'Speed', 'Standard')).toHaveAccessibleDescription('Standard · as this model starts');
});

test('somebody who only drives the thread reads the control and is told who can change it, and a place that fixes a choice says so', async ({ page }) => {
  // A developer who holds Interact and not Manage on the thread.
  await deny('dora', ['thread.manage']);
  await openThread(page, PEOPLE.dora);
  await expect(page.getByRole('textbox', { name: 'Message to the agent' })).toBeEnabled();
  const models = await openList(page, 'Model', 'GPT Sol (A)');
  await expect(models.getByText('Changing the model is for whoever manages this thread: Ada Lovelace')).toBeVisible();
  await expect(models.getByRole('menuitemradio', { name: /^GPT Sol \(B\)/ })).toBeDisabled();
  await closeByEscape(page, pickList(page, 'Model'));
  // What the thread runs with is still read, and each control says who may change it.
  const speed = chip(page, 'Speed', 'Standard');
  await expect(speed).toBeDisabled();
  await expect(speed).toHaveAccessibleDescription('Changing the model is for whoever manages this thread: Ada Lovelace');
  await expect((await openList(page, 'Access', 'None')).getByRole('menuitemradio', { name: 'Daybreak Blue', exact: true })).toBeDisabled();
  await closeByEscape(page, pickList(page, 'Access'));
  await expect((await openContext(page)).getByRole('radio', { name: /^400K/ })).toBeDisabled();
});

test('a place that decides the choices of its threads says so, and the choices stay as they are', async ({ page }) => {
  await control('/thread/set', { thread: MAIN, lock: { scope: 'project', name: 'Web' } });
  await openThread(page);
  const speed = chip(page, 'Speed', 'Standard');
  await expect(speed).toHaveAccessibleDescription('Web decides this for its threads, so it cannot be changed here.');
  await expect(speed).toBeDisabled();
  // The model itself is still the manager's to change.
  await expect((await openList(page, 'Model', 'GPT Sol (A)')).getByRole('menuitemradio', { name: /^GPT Sol \(B\)/ })).toBeEnabled();
});

test('the model control is worked by the keyboard alone', async ({ page }) => {
  await openThread(page);
  // The list reads the models of every provider while it stands open. Until they arrive it holds the thread's own
  // provider alone: eight rows or fewer, so no search field, and it opens on the row in force itself, from where the
  // first arrow leaves that row. The keys are tried on the whole list, so the pointer opens it first until its field
  // is drawn (the model in force alone is there before that read answers, and the case used to close the list then).
  const whole = await openList(page, 'Model', 'GPT Sol (A)');
  await expect(whole.getByRole('menuitemradio', { name: 'GPT Sol (A)', exact: true, checked: true })).toBeEnabled();
  await expect(whole.getByRole('textbox', { name: 'Find a model', exact: true })).toBeVisible();
  await closeByEscape(page, whole);
  const model = chip(page, 'Model', 'GPT Sol (A)');
  await model.focus();
  await page.keyboard.press('Enter');
  const models = pickList(page, 'Model');
  await expect(models).toBeVisible();
  // The whole list opens with the keyboard in its field.
  await expect(models.getByRole('textbox', { name: 'Find a model', exact: true })).toBeFocused();
  // A list takes one stop, and the arrow keys move within it, from the model in force.
  await page.keyboard.press('ArrowDown');
  await expect(models.getByRole('menuitemradio', { name: 'GPT Sol (A)', exact: true })).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(models.getByRole('menuitemradio', { name: 'GPT Sol (B)', exact: true })).toBeFocused();
  // The row in focus may have a tooltip of its own (its words are cut): that layer takes the first Escape, so Escape is pressed until the list is closed.
  await closeByEscape(page, models);
  await expect(model).toBeFocused();
  // The speed is the next stops on: its switch is pressed with Space, and keeps the focus.
  const speed = chip(page, 'Speed');
  for (let step = 0; step < 40 && !(await speed.evaluate((element) => element === document.activeElement)); step += 1) await page.keyboard.press('Tab');
  await expect(speed).toBeFocused();
  await page.keyboard.press('Space');
  await expect(chip(page, 'Speed', 'Fast')).toHaveAttribute('aria-pressed', 'true');
  await expect(chip(page, 'Speed', 'Fast')).toBeFocused();
  await expect(chip(page, 'Model', 'GPT Sol (A)')).toHaveCount(1);
  await expect(chip(page, 'Effort', 'Medium')).toHaveCount(1);
});

// ---------------------------------------------------------------- the box and the footer

const composer = (page: Page) => page.getByRole('textbox', { name: 'Message to the agent' });

test('/speed, /access and /context are in the box where the model has them, open the control on the choice they name, and make a choice written out', async ({ page }) => {
  await openThread(page);
  await composer(page).fill('/');
  const list = page.getByRole('listbox', { name: 'Commands' });
  // Beside the commands of the model's choices the box lists /fast (the speed's switch written out), /side and /btw (a question on
  // the side), /plan, /fork and /directory, all added with the separate controls (ac5282d505), as Codex and Claude list them.
  await expect(list.getByRole('option')).toHaveCount(14);
  for (const name of ['/model', '/effort', '/speed', '/access', '/context', '/fast', '/goal', '/side', '/btw', '/plan', '/fork', '/directory', '/file', '/document']) await expect(list.getByRole('option', { name })).toBeVisible();
  // One begins with what was typed; Enter runs it, and the control opens on its choice.
  await composer(page).fill('/sp');
  await expect(list.getByRole('option')).toHaveCount(1);
  await composer(page).press('Enter');
  await expect(composer(page)).toHaveValue('');
  await expect(pickList(page, 'Speed')).toBeVisible();
  await closeByEscape(page, pickList(page, 'Speed'));

  // Written out with what to choose, the command makes the choice.
  await composer(page).fill('/speed fast');
  await composer(page).press('Enter');
  await expect(composer(page)).toHaveValue('');
  await expect(chip(page, 'Speed', 'Fast')).toHaveCount(1);
  await composer(page).fill('/context 400k');
  await composer(page).press('Enter');
  await expect(composer(page)).toHaveValue('');
  await expect((await openContext(page)).locator('[data-runs-with="context"]')).toHaveText('400K · chosen for this thread');
  await closeByEscape(page, contextCard(page));
  await composer(page).fill('/access daybreak blue');
  await composer(page).press('Enter');
  await expect(chip(page, 'Access', 'Daybreak Blue')).toHaveCount(1);
  await composer(page).fill('/speed standard');
  await composer(page).press('Enter');
  await expect(chip(page, 'Speed', 'Standard')).toHaveCount(1);
  // The rest stays as it was: GPT Sol (A) at Medium, with Daybreak Blue and 400K.
  await expect(chip(page, 'Model', 'GPT Sol (A)')).toHaveCount(1);
  await expect(chip(page, 'Effort', 'Medium')).toHaveCount(1);
  await expect(chip(page, 'Access', 'Daybreak Blue')).toHaveCount(1);
  await expect((await openContext(page)).locator('[data-runs-with="context"]')).toHaveText('400K · chosen for this thread');
  await closeByEscape(page, contextCard(page));

  // What is not open for this model is said, and nothing is sent.
  await composer(page).fill('/speed turbo');
  await composer(page).press('Enter');
  await expect(page.getByRole('alert').filter({ hasText: 'is not open for this model' })).toContainText('Speed “turbo” is not open for this model. Open: Standard, Fast.');
  await expect(composer(page)).toHaveValue('/speed turbo');
  await composer(page).fill('/context 5');
  await composer(page).press('Enter');
  await expect(page.getByRole('alert').filter({ hasText: 'At least 32K.' })).toBeVisible();
  // A message that only begins with a slash goes as a message.
  await composer(page).fill('/etc/hosts is wrong');
  await expect(page.getByRole('listbox', { name: 'Commands' })).toHaveCount(0);
});

test('/speed opens the list of speeds on the one in force, ready for the arrow keys', async ({ page }) => {
  await openThread(page);
  await composer(page).fill('/speed');
  await composer(page).press('Enter');
  await expect(pickList(page, 'Speed')).toBeVisible();
  await expect(pickList(page, 'Speed').getByRole('menuitemradio', { name: 'Standard', checked: true })).toBeFocused();
});

test('the commands of a model that has none of the three leave them out, and a reader who may not manage the thread sees them disabled with the reason', async ({ page }) => {
  await emit(MAIN, { thread: { model: 'gpt-mini', model_display: 'GPT Mini', effort: null } });
  await deny('dora', ['thread.manage']);
  await openThread(page, PEOPLE.dora);
  await composer(page).fill('/');
  const list = page.getByRole('listbox', { name: 'Commands' });
  // /model and /effort, and the commands added with the separate controls (ac5282d505) that do not depend on the model's three:
  // /goal, /side, /btw, /plan, /fork, /directory, /file and /document.
  await expect(list.getByRole('option')).toHaveCount(10);
  await expect(list.getByRole('option', { name: /^\/speed/ })).toHaveCount(0);
  await expect(list.getByRole('option', { name: /^\/access/ })).toHaveCount(0);
  await expect(list.getByRole('option', { name: /^\/context/ })).toHaveCount(0);
  await expect(list.getByRole('option', { name: /^\/fast/ })).toHaveCount(0);
  await expect(list.getByRole('option', { name: /^\/goal/ })).toBeVisible();
  await expect(list.getByRole('option', { name: /^\/model/ })).toHaveAttribute('aria-disabled', 'true');
  await expect(list.getByText('Changing the model is for whoever manages this thread: Ada Lovelace').first()).toBeVisible();
  await composer(page).press('Enter');
  await expect(pickList(page, 'Model')).toHaveCount(0);
  await expect(page.getByRole('alert').filter({ hasText: 'Changing the model is for whoever manages this thread' })).toBeVisible();
});

test('the footer of a turn says what the turn ran with: its speed, its access program and its context', async ({ page }) => {
  await playScene(MAIN, 'history');
  const ran = (params: Record<string, unknown>) =>
    emit(MAIN, {
      turns: [{ ...turn('t2', { ordinal: 2, state: 'completed', inputId: 'in-2', startedAt: '2026-10-01T10:10:00.000Z', completedAt: '2026-10-01T10:15:00.000Z', model: 'gpt-sol', effort: 'medium', tokens: 41_900, params }), model_display: 'GPT Sol (A)' }],
    });
  await ran({ service_tier: 'fast', cyber_access_program: 'Daybreak Blue', context: 400_000, context_window: 272_000 });
  await openThread(page);
  const footer = page.locator('[data-footer="t2"]');
  await expect(footer).toContainText('GPT Sol (A) (Medium)');
  await expect(footer).toContainText('Options: Fast, Daybreak Blue, and 400K');
  // A turn at the ordinary speed and with no program says nothing of them, and the context it ran with.
  await ran({ context: 1_000_000, context_window: 272_000 });
  await expect(footer).toContainText('GPT Sol (A) (Medium)');
  await expect(footer).toContainText('1M');
  await expect(footer).not.toContainText('Fast');
  // A turn that recorded nothing says nothing.
  await ran({});
  await expect(footer).toContainText('GPT Sol (A) (Medium)');
  await expect(footer).not.toContainText('1M');
});
