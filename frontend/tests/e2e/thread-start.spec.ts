/** A thread made through the dialog of a topic: what it offers and from what it starts, the thread it makes and opens, and the refusal that says what is missing. */
import { expect, type Page, test } from '@playwright/test';

import { ACME, deny, DOUBLE, PEOPLE, scenario, signIn, threadHeld, mainArea } from './support.ts';
import { id, KIND, RUNS_ON } from '../doubles/fixtures.ts';

test.beforeEach(async () => {
  await scenario();
});

const dialog = (page: Page) => page.getByRole('dialog', { name: 'New thread in Fix login' });
/** The name of the thread: not the name of the environment that can be registered in the same dialog. */
const nameField = /^Name\s*\(optional\)$/;
const tree = (page: Page) => page.getByRole('tree', { name: 'Organizations, projects, topics and threads' });

async function openDialog(page: Page, person: { login: string; password: string } = PEOPLE.ada): Promise<void> {
  await signIn(page, person);
  await page.goto(`/topic/${ACME.fixLogin}`);
  await mainArea(page).getByRole('tab', { name: /^Threads/ }).click();
  await page.getByRole('tabpanel', { name: /^Threads/ }).getByRole('button', { name: 'New thread', exact: true }).click();
  await expect(dialog(page)).toBeVisible();
  await dialog(page).getByRole('button', { name: 'Options', exact: true }).click();
}

test('a thread is made from the defaults of its place, with a name and a first message, and then opened', async ({ page }) => {
  await openDialog(page);
  const form = dialog(page);

  // The provider is the model's: the models of what may be run on come first, in groups under the provider's name, and what may not is said last with why.
  const model = form.getByRole('button', { name: /^Model:/ });
  await expect(model).toContainText('GPT-5.4');
  await model.click();
  const list = page.getByRole('dialog', { name: 'Model', exact: true });
  await expect(list.getByText('OpenAI key', { exact: true })).toBeVisible();
  await expect(list.getByText('Codex subscription', { exact: true })).toBeVisible();
  await expect(list.getByText('Team Anthropic', { exact: true })).toBeVisible();
  await expect(list.locator('[role="menuitemradio"][aria-checked="true"]')).toHaveCount(1);
  // What may not be chosen stands last under its own heading, two rows here: a provider that needs setting up, and a model that is switched off.
  await expect(list.locator('[role="menuitemradio"]:disabled')).toHaveCount(2);
  await page.keyboard.press('Escape');
  // The environment that the topic names is the one chosen, and the agent follows the provider of the model.
  await expect(form.getByRole('combobox', { name: 'Where it runs' })).toHaveValue(/Workspace/u);
  await expect(form.getByRole('button', { name: /^Agent:/ })).toContainText('Codex');

  await form.getByRole('textbox', { name: nameField }).fill('Investigate the flaky test');
  await form.getByRole('textbox', { name: 'First message' }).fill('Please look at the flaky test');
  await form.getByRole('button', { name: 'Create thread' }).click();

  // The thread opens; what was said first waits as its first input; the socket is connected for it.
  await expect(page).toHaveURL(/\/thread\//);
  await expect(page.getByRole('heading', { name: 'Investigate the flaky test' })).toBeVisible();
  await expect(page.getByText('Please look at the flaky test')).toBeVisible();
  await expect(page.getByText('Idle', { exact: true })).toBeVisible();
  await expect(page.getByRole('textbox', { name: 'Message to the agent' })).toBeVisible();
  await expect(tree(page).getByRole('treeitem', { name: /Investigate the flaky test/ })).toBeVisible();

  const id = /\/thread\/([^/?]+)/.exec(page.url())?.[1] ?? '';
  const held = await threadHeld(id);
  expect(held.inputs.map((input) => [input.state, input.content[0]?.text])).toEqual([['pending', 'Please look at the flaky test']]);
});

test('a thread made with nothing chosen but a click takes the topic’s environment and the first provider that is ready', async ({ page }) => {
  await openDialog(page);
  await dialog(page).getByRole('button', { name: 'Create thread' }).click();
  await expect(page).toHaveURL(/\/thread\//);
  await expect(page.getByRole('heading', { name: 'New thread' })).toBeVisible();
  await expect(page.getByText('Send the first message')).toBeVisible();
});

test('a refusal says what is missing and whom to ask, and the dialog stays with what was written in it', async ({ page }) => {
  // Give the ordinary caller a real owned environment before testing the lost topic right.
  const login = await fetch(`${DOUBLE}/api/v1/auth/login`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(PEOPLE.dora) });
  expect(login.ok).toBe(true);
  const { access_token: token } = await login.json() as { access_token: string };
  const made = await fetch(`${DOUBLE}/api/v1/environments`, { method: 'POST', headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token}` }, body: JSON.stringify({ name: 'Owned workspace', home_node_id: ACME.fixLogin, template_id: RUNS_ON.defaultTemplate, host_id: id(KIND.host, 1) }) });
  expect(made.ok).toBe(true);
  await openDialog(page, PEOPLE.dora);
  const form = dialog(page);
  await form.getByRole('combobox', { name: 'Where it runs' }).click();
  await page.getByRole('option', { name: /^Owned workspace/ }).click();
  await expect(form.getByRole('combobox', { name: 'Where it runs' })).toHaveValue(/Owned workspace/);
  await form.getByRole('textbox', { name: nameField }).fill('Not allowed');
  const create = form.getByRole('button', { name: 'Create thread' });
  await expect(create).toBeEnabled();
  // Somebody takes the right away after the page was loaded: the page still believes it, the server does not.
  await deny('dora', ['topic.start_threads']);
  const refused = page.waitForResponse((response) => response.request().method() === 'POST'
    && new URL(response.url()).pathname === `/api/v1/topics/${ACME.fixLogin}/threads`);
  await create.click();
  expect((await refused).status()).toBe(403);

  const refusal = form.getByRole('alert');
  await expect(refusal).toContainText('You do not have access to this.');
  await refusal.getByRole('button', { name: 'Review access', exact: true }).click();
  const review = page.getByRole('dialog', { name: 'Review access', exact: true });
  await expect(review.getByText('You can’t start threads in Fix login.', { exact: true })).toBeVisible();
  await expect(review).toContainText('Fix login');
  await expect(review).toContainText('Ask Ada Lovelace.');
  await review.getByRole('button', { name: 'Close', exact: true }).click();
  await expect(form.getByRole('textbox', { name: nameField })).toHaveValue('Not allowed');
  await expect.poll(() => new URL(page.url()).pathname).toBe(`/topic/${ACME.fixLogin}`);
  expect(new URL(page.url()).searchParams.get('tab')).toBe('threads');
});

test('a provider that is not ready cannot be chosen, and the dialog says why', async ({ page }) => {
  await openDialog(page);
  const form = dialog(page);
  // The provider is the model's: the list of models is where a provider is chosen, and one that is not ready is a row that cannot be chosen, with its reason.
  await form.getByRole('button', { name: /^Model:/ }).click();
  const list = page.getByRole('dialog', { name: 'Model', exact: true });
  const fresh = list.getByRole('menuitemradio', { name: /Fresh key/ });
  await expect(fresh).toBeDisabled();
  await expect(fresh).toContainText('Needs setup');
  await expect(list.getByRole('menuitemradio', { name: /GPT-4\.1/ })).toBeDisabled();
  // A vendor-limited provider remains a choice: its models can be chosen, and its heading says that it is at its limit.
  await expect(list.getByText('Claude subscription, at its limit', { exact: true })).toBeVisible();
  await expect(list.getByRole('menuitemradio', { name: /Claude Opus 5/ })).toBeEnabled();
  await page.keyboard.press('Escape');
  await expect(form.getByRole('button', { name: /^Model:/ })).toContainText('GPT-5.4');
});

const OWN_DIRECTORY_VIEWS = [
  { name: 'wide-light', size: { width: 1440, height: 900 }, theme: 'light' as const },
  { name: 'wide-dark', size: { width: 1440, height: 900 }, theme: 'dark' as const },
  { name: 'narrow-light', size: { width: 400, height: 860 }, theme: 'light' as const },
  { name: 'narrow-dark', size: { width: 400, height: 860 }, theme: 'dark' as const },
];
/** Where the screenshots go, when they are asked to be kept. */
const OWN_DIRECTORY_SHOTS = process.env.OWN_DIRECTORY_SHOTS ?? '';

for (const view of OWN_DIRECTORY_VIEWS) test(`the list of where a thread runs offers another directory of the person's computer, in place (${view.name})`, async ({ page }) => {
  await page.setViewportSize(view.size);
  await page.emulateMedia({ colorScheme: view.theme });
  await signIn(page, PEOPLE.ada);
  await page.goto(`/topic/${ACME.fixLogin}`);
  await mainArea(page).getByRole('tab', { name: /^Threads/ }).click();
  await page.getByRole('tabpanel', { name: /^Threads/ }).getByRole('button', { name: 'New thread', exact: true }).click();
  const form = dialog(page);
  await expect(form).toBeVisible();
  const where = form.getByRole('combobox', { name: 'Where it runs' });
  await where.click();
  // After the environments, one row for each connected machine the person may use; a machine that is offline has none.
  const row = page.getByRole('option', { name: 'Another directory on ada-laptop…' });
  await expect(row).toBeVisible();
  await expect(page.getByRole('option', { name: /Another directory on build-box/u })).toHaveCount(0);
  if (OWN_DIRECTORY_SHOTS !== '') await page.screenshot({ path: `${OWN_DIRECTORY_SHOTS}/where-${view.name}-1-list.png` });
  await row.click();
  // The roots of that machine and the short rest typed stand under the field; Options keeps only "Make an environment".
  const root = form.getByRole('combobox', { name: 'Root on ada-laptop' });
  await expect(root).toBeVisible();
  await expect(form.getByRole('combobox', { name: 'Subdirectory' })).toBeVisible();
  await expect(form.getByRole('button', { name: 'Use this directory' })).toBeVisible();
  await expect(form.getByText('A directory on one of your machines')).toHaveCount(0);
  if (OWN_DIRECTORY_SHOTS !== '') await page.screenshot({ path: `${OWN_DIRECTORY_SHOTS}/where-${view.name}-2-open.png` });
  // The directory is not chosen until it is used: while its control stands open the dialog makes no thread, which
  // would be one in the environment that stood before, and says what to do.
  const create = form.getByRole('button', { name: 'Create thread' });
  await expect(create).toBeDisabled();
  await expect(create).toHaveAttribute('title', 'Use the directory or cancel it to go on.');
  await form.locator('[data-another-directory]').getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(root).toHaveCount(0);
  await expect(create).toBeEnabled();
});
