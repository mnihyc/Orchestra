/** A row of a list of resources has every act its page has, through the same entries: the acts of an MCP server, a mount, a skill and a pool. */
import { expect, test, type Page } from '@playwright/test';
import { resourceFixtures } from '../../e2e/layout-fixtures.ts';
import { POOL_ID, SKILL_ID } from '../../e2e/layout-routes.ts';
import { id } from '../doubles/fixtures.ts';
import { scenario, signIn } from './support';

const KINDS = [
  { kind: 'mcp', name: 'Project search', page: id(0x31, 1), row: ['Move…', 'Duplicate', 'Duplicate to…', 'Open', 'Edit', 'Copy link', 'Share…', 'Delete'] },
  { kind: 'mounts', name: 'Reference files', page: id(0x32, 1), row: ['Move…', 'Duplicate', 'Duplicate to…', 'Open', 'Edit', 'Copy data', 'Copy link', 'Share…', 'Delete', 'Clean up…'] },
  { kind: 'skills', name: 'pdf-tools', page: SKILL_ID, row: ['Move…', 'Duplicate', 'Duplicate to…', 'Open', 'Add version', 'Copy link', 'Share…', 'Delete', 'Clean up…'] },
  { kind: 'pools', name: 'Team models', page: POOL_ID, row: ['Open', 'Edit', 'Duplicate', 'Move home', 'Try again now', 'Share…', 'Copy link', 'Delete…', 'Clean up…'] },
] as const;

const labels = async (page: Page, button: RegExp): Promise<string[]> => {
  await page.getByRole('button', { name: button }).first().click();
  const menu = page.getByRole('menu');
  await expect(menu).toBeVisible();
  const entries = (await menu.getByRole('menuitem').allInnerTexts()).map((label) => label.split('\n')[0] ?? label);
  await page.keyboard.press('Escape');
  await expect(menu).toBeHidden();
  return entries;
};

for (const one of KINDS) test(`a ${one.kind} row has its own page's acts`, async ({ page }) => {
  await scenario(); await signIn(page); await resourceFixtures(page);
  await page.goto(`/resources/${one.kind}`);
  await expect(page.locator('[data-resource-name]').first()).toBeVisible();
  const row = await labels(page, new RegExp(`^Actions for ${one.name}`));
  expect(row).toEqual(one.row);
  await page.goto(`/resources/${one.kind}/${one.page}`);
  await expect(page.getByRole('heading', { name: one.name, level: 1 })).toBeVisible();
  if (one.kind === 'pools') {
    // The page shows its acts as buttons; each is an entry of the row.
    const buttons = ['Share', 'Duplicate', 'Edit', 'Move home'];
    for (const button of buttons) await expect(page.getByRole('button', { name: button, exact: true })).toBeVisible();
    for (const act of ['Share…', 'Duplicate', 'Edit', 'Move home', 'Try again now', 'Delete…']) expect(row).toContain(act);
    return;
  }
  const details = page.getByRole('button', { name: /^Details/ });
  if (await details.count() > 0) await details.first().click();
  const menu = await labels(page, new RegExp(`^Actions for ${one.name}`));
  for (const act of menu) expect(row, `${one.name}: the page has ${act}`).toContain(act);
});

/** A page that is not loaded again: what it holds in its window outlives every act of the case. */
const keepWindow = (page: Page) => page.evaluate(() => { (window as unknown as { kept: boolean }).kept = true; });
const windowKept = (page: Page) => page.evaluate(() => (window as unknown as { kept?: boolean }).kept === true);

for (const one of [
  { kind: 'skills', name: 'pdf-tools', act: 'Delete', question: () => 'alertdialog' as const, confirm: 'Delete' },
  { kind: 'mcp', name: 'Project search', act: 'Delete', question: () => 'alertdialog' as const, confirm: 'Delete' },
  { kind: 'pools', name: 'Team models', act: 'Delete…', question: () => 'alertdialog' as const, confirm: 'Delete Team models' },
  { kind: 'mounts', name: 'Reference files', act: 'Delete', question: () => 'dialog' as const, confirm: 'Delete' },
] as const) test(`deleting a ${one.kind} row from its menu takes the row out of the list, with no reload`, async ({ page }) => {
  await scenario(); await signIn(page); await resourceFixtures(page);
  await page.goto(`/resources/${one.kind}`);
  const name = page.locator('[data-resource-name]').getByText(one.name, { exact: true });
  await expect(name).toBeVisible();
  await keepWindow(page);
  await page.getByRole('button', { name: new RegExp(`^Actions for ${one.name}`) }).first().click();
  await page.getByRole('menuitem', { name: one.act, exact: true }).click();
  const question = page.getByRole(one.question());
  await expect(question).toBeVisible();
  await question.getByRole('button', { name: one.confirm, exact: true }).click();
  // A mount's deletion is a job with a result to close; the others end with the question.
  if (one.kind === 'mounts') await question.locator('[data-action="dismiss"]').click();
  await expect(question).toBeHidden();
  await expect(name).toHaveCount(0);
  expect(await windowKept(page)).toBe(true);
});

test('a row\'s Delete question can be cancelled and leaves the row as it was', async ({ page }) => {
  await scenario(); await signIn(page); await resourceFixtures(page);
  await page.goto('/resources/skills');
  await page.getByRole('button', { name: /^Actions for pdf-tools/ }).first().click();
  await page.getByRole('menuitem', { name: 'Delete', exact: true }).click();
  const question = page.getByRole('alertdialog', { name: /pdf-tools/ });
  await expect(question).toBeVisible();
  await question.getByRole('button', { name: 'Cancel' }).click();
  await expect(question).toBeHidden();
  await expect(page.locator('[data-resource-name]').getByText('pdf-tools', { exact: true })).toBeVisible();
});

test('the rows of an MCP server, a mount and a pool open the dialogs their pages open', async ({ page }) => {
  await scenario(); await signIn(page); await resourceFixtures(page);
  for (const [kind, name, act, dialog] of [
    ['mcp', 'Project search', 'Delete', /Project search/],
    ['mounts', 'Reference files', 'Delete', /^Delete/],
    ['pools', 'Team models', 'Delete…', /Team models/],
    ['pools', 'Team models', 'Move home', /Team models|home/i],
    ['pools', 'Team models', 'Duplicate', /Duplicate Team models/],
    ['pools', 'Team models', 'Edit', /pool/i],
  ] as const) {
    await page.goto(`/resources/${kind}`);
    await page.getByRole('button', { name: new RegExp(`^Actions for ${name}`) }).first().click();
    await page.getByRole('menuitem', { name: act, exact: true }).click();
    await expect(page.getByRole('dialog', { name: dialog }).or(page.getByRole('alertdialog', { name: dialog })).first(), `${kind}: ${act}`).toBeVisible();
    await page.keyboard.press('Escape');
  }
});
