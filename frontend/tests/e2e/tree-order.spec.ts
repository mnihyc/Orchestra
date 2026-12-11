/** The order of the tree: each person's own choice in each org, kept by the server for every device, and the org's own order, which an owner or admin saves from the order they see. */
import { expect, type Page, test } from '@playwright/test';

import { scenario, signIn } from './support.ts';

test.beforeEach(async () => { await scenario(); });

const bar = (page: Page) => page.getByRole('navigation', { name: 'Navigation' });
const tree = (page: Page) => page.getByRole('tree', { name: 'Organizations, projects, topics and threads' });

async function viewMenu(page: Page) {
  await bar(page).getByRole('button', { name: 'View options' }).click();
  return page.getByRole('menu', { name: 'View options' });
}

/** The places that lie directly in Acme, in the order the tree shows them. */
async function top(page: Page): Promise<string[]> {
  const names = await tree(page).locator('[role="treeitem"] a > span.truncate').allTextContents();
  return names.filter((name) => ['Research', 'Infra', 'Payroll', 'Shop'].includes(name));
}

test('a person orders their tree for every device, and an admin makes that order the org’s own', async ({ page }) => {
  await signIn(page);
  await page.goto('/org/acme');
  // The fake world's team keeps its tree by name; a department stands before the projects in every order.
  await expect.poll(() => top(page)).toEqual(['Research', 'Infra', 'Payroll', 'Shop']);

  await (await viewMenu(page)).getByRole('menuitemradio', { name: 'Newest' }).click();
  await expect.poll(() => top(page)).toEqual(['Research', 'Shop', 'Payroll', 'Infra']);
  // The server keeps it: the page read again, as another device would, shows the same.
  await page.reload();
  await expect.poll(() => top(page)).toEqual(['Research', 'Shop', 'Payroll', 'Infra']);

  // The admin makes it the order of everybody who follows the org's own, and follows it themself.
  await (await viewMenu(page)).getByRole('menuitem', { name: 'Save for everyone in Acme' }).click();
  await expect(page.getByText('Everyone in Acme now sees this order unless they chose their own', { exact: true })).toBeVisible();
  await (await viewMenu(page)).getByRole('menuitemradio', { name: 'Defaults' }).click();
  await expect.poll(() => top(page)).toEqual(['Research', 'Shop', 'Payroll', 'Infra']);
  await (await viewMenu(page)).getByRole('menuitemradio', { name: 'Name' }).click();
  await expect.poll(() => top(page)).toEqual(['Research', 'Infra', 'Payroll', 'Shop']);
});

test('a row dropped on another place moves there at once, and the notice takes it back with Undo', async ({ page }) => {
  await signIn(page);
  await page.goto('/org/acme');
  const row = (name: string) => tree(page).getByRole('treeitem', { name: new RegExp(`^${name}( |$)`) });
  /** The rows of the tree in the order they stand, by name. */
  const order = () => tree(page).locator('[role="treeitem"] a > span.truncate').allTextContents();
  const between = async (name: string, after: string, before: string) => { const names = await order(); return names.indexOf(after) < names.indexOf(name) && names.indexOf(name) < names.indexOf(before); };
  await expect(row('Infra')).toBeVisible();
  // Web lies in Research: its topics show once both are open.
  await row('Research').press('ArrowRight');
  await expect(row('Web')).toBeVisible();
  await row('Web').press('ArrowRight');
  await expect(row('Upgrade deps')).toBeVisible();
  await expect.poll(() => between('Upgrade deps', 'Web', 'Infra')).toBe(true);

  await row('Upgrade deps').getByRole('link').first().dragTo(row('Infra').getByRole('link').first());
  // No dialog stands between the drop and the move: the notice says where it went and offers the way back.
  await expect(page.getByText('Upgrade deps moved to Acme / Infra', { exact: true })).toBeVisible();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  await expect.poll(async () => { const names = await order(); return names.indexOf('Upgrade deps') > names.indexOf('Infra'); }).toBe(true);
  await page.getByRole('button', { name: 'Undo', exact: true }).click();
  // Back where it was.
  await expect.poll(() => between('Upgrade deps', 'Web', 'Infra')).toBe(true);
});
