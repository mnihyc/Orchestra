/** A machine added with every default also has its agent programs: the dialog goes on after the folder (found, profile, the sign-in registered by the system or on one press), and the first thread starts with them. */
import { appendFileSync } from 'node:fs';

import { expect, type Page, test } from '@playwright/test';

import { ACME } from '../doubles/fixtures.ts';
import { PEOPLE, scenario, signIn } from './support.ts';

const DOUBLE = `http://127.0.0.1:${process.env.ORCH_DOUBLE_PORT ?? '31871'}`;
/** Where the walk's screenshots go, when it is asked to keep them. */
const SHOTS = process.env.FIRST_DAY_SHOTS ?? '';

async function resourceControl(path: string, body: unknown = {}): Promise<unknown> {
  const response = await fetch(`${DOUBLE}/__double/resources${path}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  if (!response.ok) throw new Error(`the fake API refused ${path}: ${response.status}`);
  return response.status === 204 ? null : response.json();
}

test.beforeEach(async () => { await scenario(); });

const VIEWS = [
  { name: 'wide-light', size: { width: 1440, height: 900 }, theme: 'light' as const },
  { name: 'wide-dark', size: { width: 1440, height: 900 }, theme: 'dark' as const },
  { name: 'narrow-light', size: { width: 400, height: 860 }, theme: 'light' as const },
  { name: 'narrow-dark', size: { width: 400, height: 860 }, theme: 'dark' as const },
];

async function shoot(page: Page, view: string, step: string): Promise<void> {
  if (SHOTS !== '') await page.screenshot({ path: `${SHOTS}/3-${view}-${step}.png` });
}

for (const view of VIEWS) test(`Add machine with every default goes from the command to a first thread with the program found (${view.name})`, async ({ page }) => {
  await page.setViewportSize(view.size);
  await page.emulateMedia({ colorScheme: view.theme });
  await signIn(page, PEOPLE.ada);
  // The topic the person was in is where New thread here starts.
  await page.goto(`/topic/${ACME.fixLogin}`);
  await expect(page.getByRole('heading', { name: 'Fix login', level: 1 })).toBeVisible();
  await expect.poll(() => page.evaluate(() => Object.entries(localStorage).some(([key, value]) => key.includes('last-place') && String(value).includes('/topic/')))).toBe(true);
  await page.goto('/resources/machines');
  await page.getByRole('button', { name: 'Add machine' }).click();
  const dialog = page.getByRole('dialog', { name: 'Add machine' });
  await shoot(page, view.name, '01-defaults');
  // One compact choice beside the folder, on by default; no separate purpose.
  await expect(dialog.getByRole('switch', { name: 'Use the agent programs found' })).toBeChecked();
  await expect(dialog.getByRole('combobox', { name: 'Use this computer for' })).toHaveCount(0);
  const requests: string[] = [];
  page.on('request', (request) => { if (request.method() !== 'GET') requests.push(`${request.method()} ${new URL(request.url()).pathname}`); });
  const counts: string[] = [];
  let seen = 0;
  page.on('request', () => { seen += 1; });
  const step = (name: string): void => { counts.push(`${name}=${seen}`); seen = 0; };
  await dialog.getByRole('button', { name: 'Show command' }).click();
  await dialog.getByRole('tab', { name: 'Linux' }).click();
  const command = dialog.locator('pre code');
  await expect(command).toContainText("--folder '~/orch' --programs found --tool-access keep");
  // Everything past the first screen is under Options, closed to begin with.
  await expect(dialog.getByRole('button', { name: 'Options' })).toHaveAttribute('aria-expanded', 'false');
  await expect(dialog.getByRole('combobox', { name: 'Tool access' })).toBeVisible();
  step('show-command');
  await shoot(page, view.name, '02-command');
  const token = /--token '([^']+)'/.exec(await command.innerText())?.[1];
  if (token === undefined) throw new Error('the command has no enrollment token');

  // Its connector lists Claude Code, which is signed in there.
  await resourceControl('/enroll', { name: 'laptop', token, roots: ['/home/ada/orch'], signed_in: true, max_sandbox: 'open',
    agent_programs: [{ kind: 'claude-code', path: '/home/ada/.local/bin/claude', version: '2.1.9', sign_in: 'signed_in' }] });
  await expect(dialog.getByText('Environment laptop · orch is ready.')).toBeVisible();
  // What the machine reports of the program's sign-in is said at once, and the system registers it by itself: nothing to press.
  await expect(dialog.getByText('Claude Code 2.1.9 is signed in on laptop')).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Check again' })).toHaveCount(0);
  await expect(dialog.getByRole('button', { name: 'Use this sign-in' })).toHaveCount(0);
  await expect(dialog.getByText('Tool access on this computer: Full access')).toBeVisible();
  step('arrival-to-found');
  await shoot(page, view.name, '03-found');
  await expect(dialog.getByRole('button', { name: 'New thread here' })).toBeVisible();
  step('registered');
  await shoot(page, view.name, '04-signed-in');
  // The dialog asked for no provider: the system made it from the machine's own report.
  expect(requests.filter((line) => line.endsWith('/providers'))).toHaveLength(0);

  await dialog.getByRole('button', { name: 'New thread here' }).click();
  const creation = page.getByRole('dialog', { name: /^New thread in/u });
  await expect(creation).toBeVisible();
  await expect(creation.getByRole('combobox').first()).toBeVisible();
  step('new-thread-here');
  await shoot(page, view.name, '05-new-thread');
  // Nothing to choose: the profile, the sign-in and the environment are the ones that were made.
  await expect(creation).toContainText('Claude Code on laptop');
  await expect(creation.locator('input[value="laptop · orch"]')).toHaveCount(1);
  await creation.getByRole('button', { name: 'Create thread' }).click();
  await expect(page).toHaveURL(/\/thread\//u);
  step('create');
  await shoot(page, view.name, '06-thread');
  // The first message goes: no stop that the dialog did not show before Create.
  const sent = page.waitForResponse((response) => response.request().method() === 'POST' && /\/messages|\/input|\/turns/u.test(new URL(response.url()).pathname));
  const composer = page.getByRole('textbox', { name: 'Message to the agent' });
  await composer.fill('Say hello');
  await page.getByRole('button', { name: 'Send', exact: true }).click();
  expect((await sent).status()).toBeLessThan(300);
  await expect(page.getByText('Say hello').first()).toBeVisible();
  step('first-message');
  await shoot(page, view.name, '07-first-message');
  // The provider has a person's name, as the profile has.
  await page.goto('/resources/providers');
  await expect(page.getByText('Claude Code on laptop').first()).toBeVisible();
  await shoot(page, view.name, '14-provider-name');
  test.info().annotations.push({ type: 'requests', description: counts.join(' ') });
  if (SHOTS !== '') appendFileSync(`${SHOTS}/requests.txt`, `${view.name}: ${counts.join(' ')}\n`);
});

/** The same dialog for a computer with no program listed, and for one whose program is not signed in. */
async function addMachine(page: Page, view: (typeof VIEWS)[number]): Promise<{ dialog: ReturnType<Page['getByRole']>; token: string }> {
  await page.setViewportSize(view.size);
  await page.emulateMedia({ colorScheme: view.theme });
  await signIn(page, PEOPLE.ada);
  await page.goto('/resources/machines');
  await page.getByRole('button', { name: 'Add machine' }).click();
  const dialog = page.getByRole('dialog', { name: 'Add machine' });
  await dialog.getByRole('button', { name: 'Show command' }).click();
  await dialog.getByRole('tab', { name: 'Linux' }).click();
  const token = /--token '([^']+)'/.exec(await dialog.locator('pre code').innerText())?.[1];
  if (token === undefined) throw new Error('the command has no enrollment token');
  return { dialog, token };
}

for (const view of VIEWS) test(`the dialog ends with what it has when no program is listed (${view.name})`, async ({ page }) => {
  const { dialog, token } = await addMachine(page, view);
  await resourceControl('/enroll', { name: 'bare-vm', token, roots: ['/home/ada/orch'], agent_programs: [] });
  await expect(dialog.getByText('No agent program found on bare-vm')).toBeVisible();
  await expect(dialog.locator('pre code').filter({ hasText: 'programs use-found' })).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Check again' })).toBeVisible();
  await shoot(page, view.name, '08-none-found');
});

for (const view of VIEWS) test(`the dialog says at once that the program is not signed in, and turns when the machine reports it signed in (${view.name})`, async ({ page }) => {
  const { dialog, token } = await addMachine(page, view);
  await resourceControl('/enroll', { name: 'cold-vm', token, roots: ['/home/ada/orch'], signed_in: true,
    agent_programs: [{ kind: 'claude-code', path: '/home/ada/.local/bin/claude', version: '2.1.9', sign_in: 'not_signed_in' }] });
  await expect(dialog.getByText('Claude Code 2.1.9 is not signed in on cold-vm: run `claude` there once and sign in')).toBeVisible();
  // Nothing to press while the machine says so: neither a sign-in to use nor a check to ask for.
  await expect(dialog.getByRole('button', { name: 'Use this sign-in' })).toHaveCount(0);
  await expect(dialog.getByRole('button', { name: 'Check again' })).toHaveCount(0);
  await shoot(page, view.name, '09-not-signed-in');
  // The person signs in there; the program says so, the line turns by itself, and the system registers the sign-in.
  await resourceControl('/program-sign-in', { name: 'cold-vm', kind: 'claude-code', state: 'signed_in' });
  await expect(dialog.getByText('Claude Code 2.1.9 is signed in on cold-vm')).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Use this sign-in' })).toHaveCount(0);
  // The system registers it: the quiet line is there while it does, and gone once the machine holds the provider.
  await expect(dialog.getByText('Registering…')).toHaveCount(0);
  await expect(dialog.getByText('is not signed in on cold-vm')).toHaveCount(0);
});

for (const view of VIEWS) test(`a program that cannot say keeps the found line, and Check again after the press (${view.name})`, async ({ page }) => {
  const { dialog, token } = await addMachine(page, view);
  await resourceControl('/enroll', { name: 'cold-vm', token, roots: ['/home/ada/orch'], signed_in: false,
    agent_programs: [{ kind: 'claude-code', path: '/home/ada/.local/bin/claude', version: '2.1.9' }] });
  await expect(dialog.getByText('Found Claude Code 2.1.9')).toBeVisible();
  await dialog.getByRole('button', { name: 'Use this sign-in' }).click();
  await expect(dialog.getByText('Claude Code 2.1.9 is not signed in on cold-vm: run `claude` there once and sign in')).toBeVisible();
  await shoot(page, view.name, '15-cannot-tell');
  await dialog.getByRole('button', { name: 'Check again' }).click();
  await expect(dialog.getByText('is not signed in on cold-vm')).toBeVisible();
});

for (const view of VIEWS) test(`the dialog says when the program is signed in but lists no model (${view.name})`, async ({ page }) => {
  const { dialog, token } = await addMachine(page, view);
  await resourceControl('/enroll', { name: 'empty-vm', token, roots: ['/home/ada/orch'], signed_in: true, no_model: true,
    agent_programs: [{ kind: 'claude-code', path: '/home/ada/.local/bin/claude', version: '2.1.9' }] });
  await dialog.getByRole('button', { name: 'Use this sign-in' }).click();
  await expect(dialog.getByText('Claude Code 2.1.9 is signed in on empty-vm, but no model could be read from it')).toBeVisible();
  await expect(dialog.getByRole('link', { name: 'Models' })).toBeVisible();
  await shoot(page, view.name, '10-no-model');
});

for (const view of VIEWS) test(`a first day with no place for a thread ends with New project (${view.name})`, async ({ page }) => {
  const { dialog, token } = await addMachine(page, view);
  await resourceControl('/enroll', { name: 'first-vm', token, roots: ['/home/ada/orch'], signed_in: true,
    agent_programs: [{ kind: 'claude-code', path: '/home/ada/.local/bin/claude', version: '2.1.9' }] });
  await expect(dialog.getByText('Environment first-vm · orch is ready.')).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'New thread here' })).toHaveCount(0);
  await shoot(page, view.name, '11-first-day');
  await dialog.getByRole('button', { name: 'New project…' }).click();
  await expect(page.getByRole('dialog', { name: /project/iu })).toBeVisible();
  await shoot(page, view.name, '12-new-project');
});
