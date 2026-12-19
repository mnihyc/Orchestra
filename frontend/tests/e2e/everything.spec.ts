/** Members and administrators use one complete hierarchy with deliberate columns, safe paths and explicit scope. */
import { expect, test } from '@playwright/test';

import { inventoryRow } from '../doubles/everything-row.ts';
import { ACME, id } from '../doubles/fixtures.ts';
import { asAdmin, signInForManagement } from './admin-mode-support.ts';
import { PEOPLE, expectAccessible, scenario, signIn } from './support.ts';

const DOUBLE = `http://127.0.0.1:${process.env.ORCH_DOUBLE_PORT ?? '31871'}`;

test.beforeEach(async () => { await scenario(); });

async function inventory(username: string, rows: ReturnType<typeof inventoryRow>[]): Promise<void> {
  const response = await fetch(`${DOUBLE}/__double/everything/rows`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ username, rows }) });
  if (!response.ok) throw new Error(`The inventory scenario was refused: ${response.status}`);
}

test('Everything leads with its list and opens one bounded Filters popup at desktop and phone widths', async ({ page }) => {
  await signIn(page, PEOPLE.vera);
  for (const width of [1440, 400]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/everything');
    const main = page.locator('[data-main-area]');
    await expect(main.getByRole('treegrid', { name: 'Everything I can see' })).toBeVisible();
    await expect(main.getByRole('heading', { name: 'Everything', exact: true, level: 1 })).toHaveCount(1);
    await expect(main.getByText('Every place and thing you can see, with the details you choose.', { exact: true })).toHaveCount(0);
    await expect(main.getByText('Use Up and Down to move, Right and Left to expand or collapse, and Enter to open.', { exact: true })).toHaveCount(0);
    await expect(main.getByRole('searchbox', { name: 'Search by name', exact: true })).toHaveCount(1);
    await expect(main.getByRole('combobox')).toHaveCount(0);
    await expect(main.getByRole('checkbox')).toHaveCount(0);
    await expect(main.getByRole('switch')).toHaveCount(0);
    const filters = page.getByRole('button', { name: 'Filters', exact: true });
    await filters.click();
    const panel = page.getByRole('dialog', { name: 'Filters', exact: true });
    await expect(panel.getByRole('combobox', { name: 'Owner', exact: true })).toBeVisible();
    const bounds = await panel.boundingBox();
    if (bounds === null) throw new Error('requested Filters must be visible');
    expect(bounds.x).toBeGreaterThanOrEqual(0);
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(width);
    await page.keyboard.press('Escape');
    await expect(panel).toHaveCount(0);
    await expect(filters).toBeFocused();
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  }
});

test('a member focuses explicit work while an ordinary readable reference stays outside it', async ({ page }) => {
  await inventory('vera', [
    inventoryRow({ id: id(49, 20), kind: 'project', name: 'Focus work', participating: true, href: '/project/work' }),
    inventoryRow({ id: id(49, 21), kind: 'project', name: 'Focus reference', participating: false, href: '/project/reference' }),
  ]);
  await signIn(page, PEOPLE.vera);
  await page.goto('/everything?q=Focus');
  const tree = page.getByRole('treegrid', { name: 'Everything I can see' });
  await expect(tree.getByRole('link', { name: 'Focus work', exact: true })).toBeVisible();
  await expect(tree.getByRole('link', { name: 'Focus reference', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Filters', exact: true }).click();
  await page.getByRole('switch', { name: 'Everything I can see', exact: true }).check();
  await page.keyboard.press('Escape');
  await expect(tree.getByRole('link', { name: 'Focus work', exact: true })).toBeVisible();
  await expect(tree.getByRole('link', { name: 'Focus reference', exact: true })).toHaveCount(0);
});

test('Active from filters activity independently of when the item was created', async ({ page }) => {
  await inventory('vera', [
    inventoryRow({ id: id(52, 1), kind: 'project', name: 'Activity current', created_at: '2026-10-01T09:00:00.000Z', last_activity: '2026-10-15T09:00:00.000Z', href: '/project/current' }),
    inventoryRow({ id: id(52, 2), kind: 'project', name: 'Activity earlier', created_at: '2026-10-01T09:00:00.000Z', last_activity: '2026-10-01T09:00:00.000Z', href: '/project/earlier' }),
  ]);
  await signIn(page, PEOPLE.vera);
  await page.goto('/everything?q=Activity');
  const tree = page.getByRole('treegrid', { name: 'Everything I can see' });
  await expect(tree.getByRole('link', { name: 'Activity earlier', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Filters', exact: true }).click();
  await page.getByLabel('Active from', { exact: true }).fill('2026-10-10');
  await expect(tree.getByRole('link', { name: 'Activity current', exact: true })).toBeVisible();
  await expect(tree.getByRole('link', { name: 'Activity earlier', exact: true })).toHaveCount(0);
  await page.getByLabel('Created from', { exact: true }).fill('2026-10-10');
  await expect(tree.getByRole('link', { name: 'Activity current', exact: true })).toHaveCount(0);
  await page.getByRole('button', { name: 'Clear filters', exact: true }).click();
  await expect(tree.getByRole('link', { name: 'Activity earlier', exact: true })).toBeVisible();
  await expect(page.getByLabel('Active from', { exact: true })).toHaveValue('');
});

test('at 400 pixels filters fold away and complete rows use the page instead of a tiny scrolling table', async ({ page }) => {
  await page.setViewportSize({ width: 400, height: 860 });
  await inventory('vera', [inventoryRow({ id: ACME.org, kind: 'org', name: 'Acme', href: '/org/acme', has_children: true }),
    ...Array.from({ length: 10 }, (_, number) => inventoryRow({ id: id(51, number + 1), kind: 'project',
      name: `A long project name that stays readable on a narrow screen ${number + 1}`, parent_id: ACME.org, href: `/project/${id(51, number + 1)}` })),
  ]);
  await signIn(page, PEOPLE.vera);
  await page.goto('/everything');
  const tree = page.getByRole('treegrid', { name: 'Everything I can see' });
  const filters = page.getByRole('button', { name: 'Filters', exact: true });
  await expect(filters).toHaveAttribute('aria-expanded', 'false');
  await expect(page.getByRole('group', { name: 'Filters', exact: true })).toHaveCount(0);
  await expect(tree).toHaveCSS('display', 'block');
  await expect(tree.locator('..')).toHaveCSS('overflow-y', 'visible');
  await page.getByRole('button', { name: 'Expand all', exact: true }).click();
  const card = tree.locator('[data-everything-row]').filter({ hasText: 'A long project name that stays readable on a narrow screen 1' }).first();
  await expect(card).toBeVisible();
  // A narrow pane sets a row's facts under its name instead of keeping a table's columns; the usual ones come without their words.
  await expect(card).toHaveCSS('display', 'flex');
  await expect(card.locator('[data-column="owner"]')).toBeVisible();
  await expect(card.locator('[data-column="last_activity"]')).toBeVisible();
  await expect.poll(() => tree.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await filters.click();
  await expect(page.getByRole('dialog', { name: 'Filters', exact: true })).toBeVisible();
  await expect(page.getByLabel('Created from', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Sort', exact: true }).click();
  await page.getByRole('menuitemradio', { name: 'Created', exact: true }).click();
  await expect(page.getByRole('group', { name: 'Sort', exact: true })).toContainText('Created');
  await page.keyboard.press('Escape');
  await expect(filters).toHaveAttribute('aria-expanded', 'false');
  await page.getByRole('button', { name: 'Columns', exact: true }).click();
  await page.getByRole('menuitemcheckbox', { name: 'Created', exact: true }).click();
  await expect(card.getByText('Created', { exact: true })).toBeVisible();
});

test('a row that names its place is one line of cells in a wide pane, and the place takes one line beside the name in a narrow one', async ({ page }) => {
  const step = { id: ACME.org, kind: 'org' as const, name: 'Acme', redacted: false };
  await inventory('vera', [inventoryRow({ id: ACME.org, kind: 'org', name: 'Acme', href: '/org/acme', has_children: true }),
    ...Array.from({ length: 3 }, (_, number) => inventoryRow({ id: id(52, number + 1), kind: 'project', name: `Plan ${number + 1}`, parent_id: ACME.org,
      place_label: 'Acme', path: [step, { id: id(52, number + 1), kind: 'project' as const, name: `Plan ${number + 1}`, redacted: false }], href: `/project/${id(52, number + 1)}` })),
  ]);
  await signIn(page, PEOPLE.vera);
  for (const width of [1440, 400]) {
    await page.setViewportSize({ width, height: 900 });
    await page.goto('/everything');
    await page.getByRole('button', { name: 'Expand all', exact: true }).click();
    const tree = page.getByRole('treegrid', { name: 'Everything I can see' });
    const row = tree.locator('[data-everything-row]').filter({ hasText: 'Plan 1' }).first();
    await expect(row).toBeVisible();
    const place = row.locator('[data-row-place]');
    await expect(place).toHaveCount(1);
    const room = await place.boundingBox();
    if (room === null) throw new Error('the place of the row must be drawn');
    // One line of small text: its basis is a width and never a height.
    expect(room.height, `the place at ${width}`).toBeLessThanOrEqual(28);
    if (width === 1440) {
      const own = await row.boundingBox(), collapsed = await tree.locator('[data-everything-row]').filter({ hasText: 'Acme' }).first().boundingBox();
      if (own === null || collapsed === null) throw new Error('the rows must be drawn');
      // As tall as a row without a place: the name, the place and the other cells share one line.
      expect(own.height, 'a placed row at 1440').toBeLessThanOrEqual(collapsed.height + 2);
    }
  }
});

test('at 400 pixels an expanded row is its name and one line of its figures, and the words come with the columns a person adds', async ({ page }) => {
  await page.setViewportSize({ width: 400, height: 860 });
  const step = { id: ACME.org, kind: 'org' as const, name: 'Acme', redacted: false };
  const owner = { id: id(1, 3), kind: 'human' as const, username: 'vera', display_name: 'Vera Keen', avatar: { text: 'V', color: 3 } };
  await inventory('vera', [inventoryRow({ id: ACME.org, kind: 'org', name: 'Acme', href: '/org/acme', has_children: true }),
    ...Array.from({ length: 3 }, (_, number) => inventoryRow({ id: id(53, number + 1), kind: 'project', name: `Plan ${number + 1}`, parent_id: ACME.org, owner,
      place_label: 'Acme', last_activity: '2026-10-15T09:00:00.000Z', path: [step, { id: id(53, number + 1), kind: 'project' as const, name: `Plan ${number + 1}`, redacted: false }], href: `/project/${id(53, number + 1)}` })),
  ]);
  await signIn(page, PEOPLE.vera);
  await page.goto('/everything');
  await page.getByRole('button', { name: 'Expand all', exact: true }).click();
  const tree = page.getByRole('treegrid', { name: 'Everything I can see' });
  const row = tree.locator('[data-everything-row]').filter({ hasText: 'Plan 1' }).first();
  await expect(row).toBeVisible();
  const figures = async () => {
    const boxes = await row.locator('td[data-column]').evaluateAll((cells) => cells.map((cell) => { const box = cell.getBoundingClientRect(); return { top: box.top, middle: box.top + box.height / 2, left: box.left, right: box.right, bottom: box.bottom }; }));
    const name = await row.locator('a[data-open]').boundingBox(), whole = await row.boundingBox();
    if (name === null || whole === null) throw new Error('the row must be drawn');
    return { boxes, name, whole };
  };
  const usual = await figures();
  expect(usual.boxes).toHaveLength(3);
  // The name's line and one line of figures: about as high as the phone's other lists (their rows are 77 px), not a card.
  expect(usual.whole.height, 'the row').toBeLessThanOrEqual(72);
  expect(Math.max(...usual.boxes.map((box) => box.middle)) - Math.min(...usual.boxes.map((box) => box.middle)), 'the figures share one line').toBeLessThan(2);
  for (const box of usual.boxes) expect(box.top, 'a figure stands under the name').toBeGreaterThanOrEqual(usual.name.y + usual.name.height - 2);
  expect(Math.min(...usual.boxes.map((box) => box.left)), 'the figures begin at the row').toBeGreaterThanOrEqual(0);
  expect(Math.max(...usual.boxes.map((box) => box.right)), 'the figures end in the pane').toBeLessThanOrEqual(400);
  // Kind, Owner and Last activity are known without their words; a column that is added brings its word.
  for (const column of ['kind', 'owner', 'last_activity']) expect((await row.locator(`td[data-column="${column}"] > span`).first().boundingBox())?.width, `the word of ${column}`).toBeLessThanOrEqual(1);
  await page.getByRole('button', { name: 'Columns', exact: true }).click();
  await page.getByRole('menuitemcheckbox', { name: 'Created', exact: true }).click();
  await expect(row.getByText('Created', { exact: true })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});

test('administrator mode keeps the table columns chosen by the person', async ({ page }) => {
  // Room for the chosen columns as a table beside both bars; a narrower pane shows them as facts under each name.
  await page.setViewportSize({ width: 1920, height: 1080 });
  await signIn(page);
  await page.goto('/everything');
  const tree = page.getByRole('treegrid', { name: 'Everything I can see' });
  await expect(tree.getByRole('columnheader', { name: 'As admin', exact: true })).toHaveCount(0);
  await page.getByRole('button', { name: 'Columns', exact: true }).click();
  await expect(page.getByRole('menuitemcheckbox', { name: 'As admin', exact: true })).toHaveCount(0);
  await page.getByRole('menuitemcheckbox', { name: 'Created', exact: true }).click();
  await expect(tree.getByRole('columnheader', { name: 'Created', exact: true })).toBeVisible();
  await asAdmin(page, true);
  await expect(tree.getByRole('columnheader', { name: 'As admin', exact: true })).toHaveCount(0);
  await asAdmin(page, false);
  await expect(tree.getByRole('columnheader', { name: 'As admin', exact: true })).toHaveCount(0);
  await expect(tree.getByRole('columnheader', { name: 'Created', exact: true })).toBeVisible();
});

test('a member finds Everything in the rail, opens levels, chooses columns, sorts and searches names at every level', async ({ page }) => {
  await page.setViewportSize({ width: 1920, height: 1080 });
  await signIn(page, PEOPLE.vera);
  await page.getByRole('navigation', { name: 'Orgs and your own places' }).getByRole('link', { name: 'Everything', exact: true }).click();
  await expect(page).toHaveURL(/\/everything/);
  const tree = page.getByRole('treegrid', { name: 'Everything I can see' });
  await expect(tree).toBeVisible();
  await expect(page.getByRole('combobox', { name: 'Scope', exact: true })).toHaveCount(0);
  await tree.getByRole('button', { name: /^Expand Acme(?: · acme)?$/ }).click();
  await expect(tree.getByRole('link', { name: 'Infra · Acme', exact: true })).toBeVisible();
  await tree.getByRole('button', { name: 'Expand Research · Acme', exact: true }).click();
  await expect(tree.getByRole('link', { name: 'Web · Acme / Research', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Columns', exact: true }).click();
  await page.getByRole('menuitemcheckbox', { name: 'Created by', exact: true }).click();
  await expect(tree.getByRole('columnheader', { name: 'Created by', exact: true })).toBeVisible();
  await tree.getByRole('button', { name: 'Name', exact: true }).click();
  await expect(tree.getByRole('columnheader', { name: 'Name', exact: true })).toHaveAttribute('aria-sort', 'descending');
  await expect(page.getByRole('group', { name: 'Sort', exact: true })).toContainText('Sort: Name, descending');
  await expect(page.getByRole('button', { name: 'Filters', exact: true })).toHaveAttribute('aria-expanded', 'false');
  await page.getByRole('searchbox', { name: 'Search by name', exact: true }).fill('fix login');
  await expect(tree.getByRole('link', { name: /Fix login/ }).first()).toBeVisible();
  await expect(tree.getByRole('link', { name: 'Infra · Acme', exact: true })).toHaveCount(0);
  await page.reload();
  await expect(tree.getByRole('columnheader', { name: 'Created by', exact: true })).toBeVisible();
  await expectAccessible(page, 'light', '[role="treegrid"]');
});

test('a shared leaf is reachable through minimal redacted path steps and a member is refused whole-system scope', async ({ page }) => {
  const outside = id(49, 1), hidden = id(49, 2), shared = id(49, 3);
  const path = [{ id: outside, kind: 'org' as const, name: null, redacted: true }, { id: hidden, kind: 'project' as const, name: null, redacted: true }];
  await inventory('vera', [
    inventoryRow({ id: outside, kind: 'org', name: null, has_children: true, created_at: null, my_access: 'path_only', path: path.slice(0, 1) }),
    inventoryRow({ id: hidden, kind: 'project', name: null, parent_id: outside, has_children: true, created_at: null, my_access: 'path_only', path }),
    inventoryRow({ id: shared, kind: 'topic', name: 'Shared release plan', parent_id: hidden, href: `/topic/${shared}`, path }),
  ]);
  await signIn(page, PEOPLE.vera);
  await page.goto('/everything');
  const tree = page.getByRole('treegrid', { name: 'Everything I can see' });
  await tree.getByRole('button', { name: 'Expand Shared with me', exact: true }).click();
  const root = tree.getByRole('row').filter({ hasText: 'Private place' });
  await expect(root).toContainText('Navigation only');
  await expect(root.getByRole('link')).toHaveCount(0);
  await expect(root.getByRole('button', { name: /Actions for/ })).toHaveCount(0);
  await root.getByRole('button', { name: 'Expand Private place', exact: true }).click();
  await tree.getByRole('button', { name: 'Expand Private place', exact: true }).click();
  await expect(tree.getByRole('link', { name: 'Shared release plan', exact: true })).toBeVisible();
  await page.goto('/everything?scope=system');
  await expect(page.getByText('You do not have access to this view. Choose what you can see instead.')).toBeVisible();
});

test('Management opens the same page with system scope and repeated department names carry their orgs', async ({ page }) => {
  const acme = id(50, 1), beta = id(50, 2), first = id(50, 3), second = id(50, 4);
  await inventory('ada', [
    inventoryRow({ id: acme, kind: 'org', name: 'Acme', has_children: true, href: `/org/${acme}` }),
    inventoryRow({ id: beta, kind: 'org', name: 'Beta', has_children: true, href: `/org/${beta}` }),
    inventoryRow({ id: first, kind: 'org', name: 'dep2', parent_id: acme, place_label: 'Acme', href: `/org/${first}` }),
    inventoryRow({ id: second, kind: 'org', name: 'dep2', parent_id: beta, place_label: 'Beta', href: `/org/${second}` }),
  ]);
  await signInForManagement(page);
  await page.goto('/admin/everything');
  await page.getByRole('link', { name: 'View the whole system', exact: true }).click();
  await expect(page).toHaveURL(/\/everything\?scope=system/);
  await page.getByRole('button', { name: 'Filters', exact: true }).click();
  await expect(page.getByRole('combobox', { name: 'Scope', exact: true })).toHaveText('System');
  await page.keyboard.press('Escape');
  const tree = page.getByRole('treegrid', { name: 'Everything I can see' });
  await page.getByRole('button', { name: 'Expand all', exact: true }).click();
  await expect(tree.getByRole('link', { name: 'dep2 · Acme', exact: true })).toBeVisible();
  await expect(tree.getByRole('link', { name: 'dep2 · Beta', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Collapse all', exact: true }).click();
  await expect(tree.getByRole('link', { name: /^dep2/ })).toHaveCount(0);
});
