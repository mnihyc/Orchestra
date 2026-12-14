/** Real browser controls on production assets, with explicit synthetic folder projections. */
import AxeBuilder from '@axe-core/playwright';
import { writeFile } from 'node:fs/promises';
import { expect, type Page, type TestInfo, test } from '@playwright/test';
import type { CopyDestinationsRequest } from '../../src/api/copyDestinations';
import type { Document } from '../../src/generated/api-types';
import { signInWithProjectionReader } from './projection-support.ts';
import { DOCS } from './documents-support.ts';
import { PEOPLE, scenario, signIn } from './support.ts';
import { documentTreeFixture, TREE } from './document-tree-support.ts';

async function capture(page: Page, info: TestInfo, name: string) {
  await page.mouse.move(0, 0); await page.evaluate(() => document.fonts.ready);
  const path = info.outputPath(`${name}.png`);
  await page.screenshot({ path, fullPage: true, animations: 'disabled' });
  await info.attach(name, { path, contentType: 'image/png' });
}

test.beforeEach(async () => { await scenario(); });
for (const width of [1440, 400]) for (const theme of ['light', 'dark'] as const) {
  test(`document folders create, copy and delete directly, and restore at ${width}/${theme}`, async ({ page }, info) => {
    await page.setViewportSize({ width, height: 900 }); await page.emulateMedia({ colorScheme: theme });
    const fixture = await documentTreeFixture(page);
    const errors: string[] = [];
    page.on('pageerror', (error) => errors.push(error.message));
    const read = await signInWithProjectionReader(page);
    fixture.showDocumentFacts(await read<Document>(`/api/v1/documents/${DOCS.plan}`));
    await page.goto('/shared');
    await page.getByRole('table', { name: 'Shared with me' }).getByRole('link', { name: 'Research', exact: true }).click();
    await expect(page.getByRole('heading', { name: 'Research', exact: true })).toBeVisible();
    await expect(page.getByRole('link', { name: 'Experiments', exact: true })).toBeVisible();
    await expect(page.getByRole('link', { name: 'Plan.md', exact: true })).toBeVisible();
    await capture(page, info, `folder-${width}-${theme}`);
    await page.getByRole('button', { name: 'New folder', exact: true }).click();
    let dialog = page.getByRole('dialog', { name: 'New folder', exact: true });
    await dialog.getByRole('textbox', { name: 'Name', exact: true }).fill('Results');
    await dialog.getByRole('button', { name: 'New folder', exact: true }).click();
    await expect(page.getByRole('link', { name: 'Results', exact: true })).toBeVisible();
    expect(fixture.requests.filter((request) => request.body?.command === 'create_folder')).toHaveLength(1);
    await page.getByRole('link', { name: 'Results', exact: true }).click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Rename', exact: true }).click();
    dialog = page.getByRole('dialog', { name: 'Rename', exact: true });
    await dialog.getByRole('textbox', { name: 'Name', exact: true }).fill('Findings');
    await dialog.getByRole('button', { name: 'Rename', exact: true }).click();
    await expect(page.getByRole('link', { name: 'Findings', exact: true })).toBeVisible();
    expect(fixture.requests.find((request) => request.body?.name === 'Findings')?.body).toMatchObject({ command: 'move', to: { kind: 'container', id: TREE.research } });
    await page.getByRole('link', { name: 'Plan.md', exact: true }).click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Rename', exact: true }).click();
    dialog = page.getByRole('dialog', { name: 'Rename', exact: true });
    await expect(dialog.getByRole('textbox', { name: 'Name', exact: true })).toHaveValue('Plan');
    await dialog.getByRole('textbox', { name: 'Name', exact: true }).fill('Reviewed plan');
    await dialog.getByRole('button', { name: 'Rename', exact: true }).click();
    await expect(page.getByRole('link', { name: 'Reviewed plan.md', exact: true })).toBeVisible();
    expect(fixture.requests.find((request) => request.body?.name === 'Reviewed plan')?.body).toMatchObject({ command: 'rename', to: null, items: [{ kind: 'document', id: TREE.plan }] });

    expect(fixture.requests.filter((request) => request.path.endsWith('/preview'))).toHaveLength(0);
    await page.getByRole('link', { name: 'Experiments', exact: true }).click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Copy to…', exact: true }).click();
    dialog = page.getByRole('dialog', { name: 'Copy to…', exact: true });
    // A folder's Copy to… finds its destination by name (TreeActions' NamePicker), not through the place hierarchy.
    await dialog.getByRole('combobox', { name: 'Destination', exact: true }).fill('Archive');
    await page.getByRole('option').filter({ hasText: 'Archive' }).click();
    await dialog.getByRole('textbox', { name: 'Name', exact: true }).fill('Experiments copy');
    await capture(page, info, `folder-copy-${width}-${theme}`);
    await dialog.getByRole('button', { name: 'Copy', exact: true }).click();
    await expect(dialog).toHaveCount(0);
    expect(fixture.requests.filter((request) => request.body?.command === 'copy')).toHaveLength(1);
    expect(fixture.requests.filter((request) => request.path.endsWith('/preview'))).toHaveLength(0);
    await page.goto(`/document-folder/${TREE.archive}`);
    const copied = page.getByRole('link', { name: 'Experiments copy', exact: true });
    await expect(copied).toBeVisible(); await copied.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Delete', exact: true }).click();
    // Nothing is asked and no preview is read: the folder goes to the trash in one act, said in one line with Undo.
    await expect(page.getByRole('dialog', { name: 'Delete', exact: true })).toHaveCount(0);
    await expect(copied).toHaveCount(0);
    await expect(page.getByText('Moved “Experiments copy” to Trash', { exact: true })).toBeVisible();
    await capture(page, info, `folder-deleted-${width}-${theme}`);
    const deletion = fixture.requests.filter((request) => request.path === '/document-tree/operations' && request.body?.command === 'delete');
    expect(deletion).toHaveLength(1);
    expect(deletion[0]?.body).toMatchObject({ deletion_plan: null, items: [{ kind: 'container' }] });
    expect(fixture.requests.filter((request) => request.path.endsWith('/preview'))).toHaveLength(0);
    await page.getByRole('radio', { name: 'Trash', exact: true }).click();
    await expect(page.getByText('Experiments copy', { exact: true })).toBeVisible();
    await page.getByRole('button', { name: 'Restore', exact: true }).click();
    await expect(page.getByText('Experiments copy', { exact: true })).toHaveCount(0);
    await page.getByRole('radio', { name: 'Current', exact: true }).click();
    await expect(copied).toBeVisible(); await copied.click();
    await expect(page.getByRole('link', { name: 'Appendix.md', exact: true })).toBeVisible();
    await capture(page, info, `folder-restored-${width}-${theme}`);
    const accessibility = await new AxeBuilder({ page }).analyze();
    expect(accessibility.violations.filter((violation) => violation.impact === 'serious' || violation.impact === 'critical')).toEqual([]);
    expect(errors).toEqual([]);
    await writeFile(info.outputPath('folder-requests.json'), JSON.stringify(fixture.requests, null, 2));
  });
}

test('rows picked in a folder go to the trash in one act, with one line and one Undo', async ({ page }) => {
  const fixture = await documentTreeFixture(page);
  await signIn(page); await page.goto(`/documents/${TREE.node}`);
  await expect(page.getByRole('link', { name: 'Research', exact: true })).toBeVisible();
  // A box ticks one row; Shift with another ticks the rows between, as a file manager does.
  await page.getByRole('checkbox', { name: 'Select Research', exact: true }).click();
  await page.keyboard.down('Shift');
  await page.getByRole('checkbox', { name: 'Select Archive', exact: true }).click();
  await page.keyboard.up('Shift');
  const bar = page.getByRole('toolbar', { name: 'Acts on the ticked rows' });
  await expect(bar).toContainText('2 selected');
  await bar.getByRole('button', { name: 'Delete', exact: true }).click();
  const notices = page.getByRole('region', { name: /^Notifications/ });
  await expect(notices.getByText(/^Moved “(Research|Archive)” and “(Research|Archive)” to Trash$/)).toBeVisible();
  await expect(page.getByRole('link', { name: 'Research', exact: true })).toHaveCount(0);
  const operations = (command: string) => fixture.requests.filter((request) => request.path === '/document-tree/operations' && request.body?.command === command);
  expect(operations('delete')).toHaveLength(1);
  expect(operations('delete')[0]?.body).toMatchObject({ deletion_plan: null });
  expect(operations('delete')[0]?.body?.items).toHaveLength(2);
  expect(operations('delete')[0]?.body?.items).toEqual(expect.arrayContaining([{ kind: 'container', id: TREE.research }, { kind: 'container', id: TREE.archive }]));
  expect(fixture.requests.filter((request) => request.path.endsWith('/preview'))).toHaveLength(0);
  await notices.getByRole('button', { name: 'Undo', exact: true }).click();
  await expect(notices.getByText(/^“(Research|Archive)” and “(Research|Archive)” are back$/)).toBeVisible();
  expect(operations('restore')).toHaveLength(1);
  expect(operations('restore')[0]?.body?.items).toEqual(operations('delete')[0]?.body?.items);
  await expect(page.getByRole('link', { name: 'Research', exact: true })).toBeVisible();
});

test('a folder-only deep link stays quiet, takes live names, and erases revoked content without opening its private node', async ({ page }, info) => {
  const fixture = await documentTreeFixture(page);
  const privateReads: string[] = [];
  page.on('request', (request) => { if (new URL(request.url()).pathname === `/api/v1/nodes/${TREE.node}`) privateReads.push(request.url()); });
  await signIn(page); await page.goto(`/document-folder/${TREE.research}`);
  await expect(page.getByRole('heading', { name: 'Research', exact: true })).toBeVisible();
  await expect(page.getByRole('link', { name: 'Plan.md', exact: true })).toBeVisible();
  const before = fixture.requests.length;
  const research = fixture.rows.get(TREE.research); if (research === undefined) throw new Error('The fixture folder is required');
  research.entry.title = research.entry.basename = 'Field research'; fixture.broadcast();
  await expect(page.getByRole('heading', { name: 'Field research', exact: true })).toBeVisible();
  expect(fixture.requests).toHaveLength(before);
  // One real idle minute, with no timer mocking or directory refresh.
  await page.waitForTimeout(60_000);
  expect(fixture.requests).toHaveLength(before);
  fixture.revoke();
  await expect(page.getByRole('link', { name: 'Plan.md', exact: true })).toHaveCount(0);
  await expect(page.getByRole('heading', { name: 'Field research', exact: true })).toHaveCount(0);
  await capture(page, info, 'folder-access-withdrawn');
  expect(privateReads).toEqual([]);
});


test('retained folder ancestors stay in inspection, including a live parent, without a live 404', async ({ page }, info) => {
  const fixture = await documentTreeFixture(page);
  const research = fixture.rows.get(TREE.research);
  if (research === undefined) throw new Error('The selected folder is required');
  research.entry.parent = { kind: 'container', id: TREE.archive };
  for (const row of fixture.rows.values()) row.standing.manage = true;
  await signIn(page); await page.goto(`/document-folder/${TREE.research}`);
  await expect(page.getByRole('heading', { name: 'Research', exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Actions for Research', exact: true }).click();
  await page.getByRole('menuitem', { name: 'Delete', exact: true }).click();
  await expect(page).toHaveURL(new RegExp(`/inspect/document_container/${TREE.research}`));
  await page.getByText('Experiments', { exact: true }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Look at it', exact: true }).click();
  await expect(page).toHaveURL(new RegExp(`/inspect/document_container/${TREE.nested}`));
  const before = fixture.requests.length;
  await expect(page.getByRole('link', { name: 'Research', exact: true })).toHaveAttribute('href', `/inspect/document_container/${TREE.research}`);
  await page.getByRole('link', { name: 'Research', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Research', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'New folder', exact: true })).toHaveCount(0);
  await page.getByRole('link', { name: 'Archive', exact: true }).click();
  await expect(page).toHaveURL(new RegExp(`/inspect/document_container/${TREE.archive}`));
  await expect(page.getByRole('link', { name: 'Open current folder', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'New folder', exact: true })).toHaveCount(0);
  expect(fixture.requests.slice(before).filter((request) => request.path.startsWith('/document-tree/entries/') && !request.query.includes('inspect_deleted=true'))).toEqual([]);
  await capture(page, info, 'retained-parent-inspection');
});


test('selected-folder rename uses its parent and Move keeps its root scope while Copy can choose another org', async ({ page }) => {
  const fixture = await documentTreeFixture(page);
  const research = fixture.rows.get(TREE.research), archive = fixture.rows.get(TREE.archive);
  if (research === undefined || archive === undefined) throw new Error('Folder fixtures are required');
  research.entry.parent = { kind: 'container', id: TREE.archive };
  for (const row of fixture.rows.values()) row.standing.manage = true;
  const outside = structuredClone(archive);
  outside.entry.item = { kind: 'container', id: '00000000-0000-4000-8091-000000000090' };
  outside.entry.root = '00000000-0000-4000-8091-000000000091'; outside.entry.node = '00000000-0000-4000-8091-000000000092';
  outside.entry.parent = { kind: 'node_docs', id: outside.entry.node }; outside.entry.title = outside.entry.basename = 'Other org folder';
  fixture.rows.set(outside.entry.item.id, outside);
  // The native judgement of a folder's destinations, in the small: a place of the folder's own org is an in-org move, the other org's is across.
  await page.route(/\/api\/v1\/copy-destinations\/judge$/u, async (route) => {
    const body = route.request().postDataJSON() as CopyDestinationsRequest;
    await route.fulfill({ json: { subject: body.subject, intent: body.intent, source_owned: true, destinations: body.destinations.map((destination) => {
      const across = destination.kind === 'node' && destination.id === outside.entry.root;
      return { destination, cross_root: across, outcome: { state: 'needs_choice', choice: across ? 'delete_preview' : 'in_org_move' } };
    }) } });
  });
  await signIn(page); await page.goto(`/document-folder/${TREE.research}`);
  await page.getByRole('button', { name: 'Actions for Research', exact: true }).click();
  await page.getByRole('menuitem', { name: 'Rename', exact: true }).click();
  let dialog = page.getByRole('dialog', { name: 'Rename', exact: true });
  await expect(dialog.getByRole('button', { name: 'Rename', exact: true })).toBeDisabled();
  await dialog.getByRole('textbox', { name: 'Name', exact: true }).fill('Field research');
  await dialog.getByRole('button', { name: 'Rename', exact: true }).click();
  await expect(page.getByRole('heading', { name: 'Field research', exact: true })).toBeVisible();
  expect(fixture.requests.find((request) => request.body?.name === 'Field research')?.body).toMatchObject({ command: 'move', items: [{ kind: 'container', id: TREE.research }], to: { kind: 'container', id: TREE.archive } });
  await page.getByRole('link', { name: 'Experiments', exact: true }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Move to…', exact: true }).click();
  dialog = page.getByRole('dialog', { name: 'Move to…', exact: true });
  // The destination place starts as the folder's own place; the folder choice below it searches only inside that place's org.
  const folderChoice = dialog.getByRole('combobox', { name: 'Folder (optional)', exact: true });
  await folderChoice.fill('Other org');
  await expect.poll(() => fixture.requests.filter((request) => request.path === '/search/names').at(-1)?.query.includes(`org_id=${research.entry.root}`)).toBe(true);
  // The folder choice is a name picker (DocumentMoveDialog's NamePicker): its hits are options.
  await expect(page.getByRole('option').filter({ hasText: 'Other org folder' })).toHaveCount(0);
  await expect(dialog.getByRole('button', { name: 'Move', exact: true })).toBeDisabled();
  await folderChoice.fill('Archive');
  await page.getByRole('option').filter({ hasText: 'Archive' }).click();
  await expect(dialog.getByRole('button', { name: 'Move', exact: true })).toBeEnabled();
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  await page.getByRole('link', { name: 'Experiments', exact: true }).click({ button: 'right' });
  await page.getByRole('menuitem', { name: 'Copy to…', exact: true }).click();
  dialog = page.getByRole('dialog', { name: 'Copy to…', exact: true });
  await dialog.getByRole('combobox', { name: 'Destination', exact: true }).fill('Other org');
  await page.getByRole('option').filter({ hasText: 'Other org folder' }).click();
  await expect(dialog.getByRole('button', { name: 'Copy', exact: true })).toBeEnabled();
  expect(fixture.requests.filter((request) => request.path.endsWith('/preview'))).toEqual([]);
});


test('an open document follows a move into a folder and renamed breadcrumbs without reloading content or reading the private node', async ({ page }, info) => {
  const fixture = await documentTreeFixture(page);
  const row = fixture.rows.get(TREE.plan);
  if (row === undefined) throw new Error('Document metadata is required');
  row.standing = { read: true, write: false, manage: false };
  row.entry.parent = fixture.root;
  const bodyReads: string[] = [], privateReads: string[] = [], privateTrees: string[] = [];
  page.on('request', (request) => {
    const path = new URL(request.url()).pathname;
    if (path === `/api/v1/documents/${TREE.plan}/sync`) bodyReads.push(path);
    if (path === `/api/v1/nodes/${TREE.node}`) privateReads.push(path);
    if (path === `/api/v1/orgs/${row.entry.root}/tree`) privateTrees.push(path);
  });
  await page.route(`**/api/v1/documents/${TREE.plan}/sync*`, async (route) => {
    const response = await route.fetch();
    const body = await response.json() as { document: Document };
    body.document.node = { id: TREE.node, kind: 'project', name: null, redacted: true };
    body.document.path = [{ id: row.entry.root, kind: 'org', name: null, redacted: true }, body.document.node];
    body.document.location = { parent: row.entry.parent, basename: row.entry.basename, ancestors: [] };
    await route.fulfill({ response, json: body });
  });
  await page.setViewportSize({ width: 1440, height: 900 });
  await signIn(page, PEOPLE.vera); privateTrees.length = 0; await page.goto(`/doc/${TREE.plan}`);
  await expect(page.getByRole('textbox', { name: 'Document text', exact: true })).toBeVisible();
  await expect.poll(() => fixture.requests.some((request) => request.path === `/document-tree/entries/${TREE.plan}`)).toBe(true);
  await expect(page.locator('article').getByRole('link', { name: 'Research', exact: true })).toHaveCount(0);
  const count = bodyReads.length;
  row.entry.parent = { kind: 'container', id: TREE.research }; fixture.broadcast();
  await expect(page.locator('article').getByRole('link', { name: 'Research', exact: true })).toBeVisible();
  const folder = fixture.rows.get(TREE.research); if (folder === undefined) throw new Error('Folder metadata is required');
  folder.entry.title = folder.entry.basename = 'Field research'; fixture.broadcast();
  const parent = page.locator('article').getByRole('link', { name: 'Field research', exact: true });
  await expect(parent).toBeVisible(); expect(bodyReads).toHaveLength(count); expect(privateReads).toEqual([]); expect(privateTrees).toEqual([]);
  await capture(page, info, 'nested-document-current-location');
  await parent.click();
  await expect(page.getByRole('heading', { name: 'Field research', exact: true })).toBeVisible();
  expect(privateReads).toEqual([]);
});
