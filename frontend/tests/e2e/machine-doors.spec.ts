/** A computer added with its doors open lets Orch change its files and open terminals; one that keeps them shut says so, with the command to run there. */
import { expect, type Page, test } from '@playwright/test';

import { PEOPLE, scenario, signIn } from './support.ts';

const DOUBLE = `http://127.0.0.1:${process.env.ORCH_DOUBLE_PORT ?? '31871'}`;
/** Where the screenshots go, when they are asked to be kept. */
const SHOTS = process.env.MACHINE_DOORS_SHOTS ?? '';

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
  if (SHOTS !== '') await page.screenshot({ path: `${SHOTS}/${view}-${step}.png` });
}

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

for (const view of VIEWS) test(`Add machine offers the two doors, on for a person's own computer (${view.name})`, async ({ page }) => {
  const { dialog } = await addMachine(page, view);
  const files = dialog.getByRole('switch', { name: 'File changes from Orch' });
  const terminal = dialog.getByRole('switch', { name: 'Terminals from Orch' });
  await expect(files).toBeChecked();
  await expect(terminal).toBeChecked();
  await expect(dialog.getByRole('switch', { name: 'Folders: Home' })).toBeChecked();
  await expect(dialog.locator('pre code')).toContainText('--programs found --tool-access keep --doors files,terminal --folders home');
  await shoot(page, view.name, '1-offered');
  await files.click();
  await expect(dialog.locator('pre code')).toContainText('--doors terminal');
  await expect(dialog.locator('pre code')).not.toContainText('--doors files');
  await terminal.click();
  await expect(dialog.locator('pre code')).not.toContainText('--doors');
  await dialog.getByRole('tab', { name: 'Windows' }).click();
  await terminal.click();
  await expect(dialog.locator('pre code')).toContainText('-Doors terminal');
  await shoot(page, view.name, '2-terminal-only');
});

async function environmentSettings(page: Page, dialog: ReturnType<Page['getByRole']>): Promise<void> {
  await expect(dialog.getByText('Environment laptop · orch is ready.')).toBeVisible();
  const href = await dialog.getByRole('link', { name: /orch/u }).first().getAttribute('href');
  if (href === null) throw new Error('the dialog names no environment');
  await page.goto(`${href}?tab=controls`);
}

for (const view of VIEWS) test(`a computer that shuts its doors says so beside the switches, with the command to run on it (${view.name})`, async ({ page }) => {
  const { dialog, token } = await addMachine(page, view);
  await resourceControl('/enroll', { name: 'laptop', token, roots: ['/home/ada/orch'], doors: [], agent_programs: [] });
  await environmentSettings(page, dialog);
  const files = page.getByRole('switch', { name: 'Allow writing from outside' });
  const terminal = page.getByRole('switch', { name: 'Allow a terminal' });
  await expect(files).toBeDisabled();
  await expect(terminal).toBeDisabled();
  // The command stands in the product's command box, with its copy act.
  const filesNote = page.locator('[data-machine-door="files"]').first();
  const terminalNote = page.locator('[data-machine-door="terminal"]').first();
  await expect(filesNote).toContainText('laptop takes no files from Orch. Allow it on laptop:');
  await expect(filesNote.locator('code')).toHaveText('orch-connector policy set environment.remote_write true');
  await expect(filesNote.getByRole('button', { name: 'Copy the command' })).toBeVisible();
  await expect(terminalNote).toContainText('Terminals are turned off on laptop by its owner. Allow it on laptop:');
  await expect(terminalNote.locator('code')).toHaveText('orch-connector policy set environment.terminal true');
  await expect(terminalNote.getByRole('button', { name: 'Copy the command' })).toBeVisible();
  await shoot(page, view.name, '3-shut');
});

for (const view of VIEWS) test(`a computer that allows its doors leaves the switches to Orch (${view.name})`, async ({ page }) => {
  const { dialog, token } = await addMachine(page, view);
  await resourceControl('/enroll', { name: 'laptop', token, roots: ['/home/ada/orch'], doors: ['files', 'terminal'], agent_programs: [] });
  await environmentSettings(page, dialog);
  await expect(page.getByRole('switch', { name: 'Allow writing from outside' })).toBeEnabled();
  await expect(page.getByRole('switch', { name: 'Allow a terminal' })).toBeEnabled();
  await expect(page.getByText(/takes no files from Orch/u)).toHaveCount(0);
  await shoot(page, view.name, '4-open');
});
