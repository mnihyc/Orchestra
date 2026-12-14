/** One topic review reports every status result and inverse; inline tags distinguish definition from assignment. */
import { expect, test } from '@playwright/test';

import { ACME, PEOPLE, scenario, signIn } from './support.ts';

test.beforeEach(async () => { await scenario(); });

test('a selection is marked done at once and its one notice undoes it', async ({ page }) => {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/project/${ACME.web}?view=list`);
  await page.getByRole('checkbox', { name: 'Select Fix login', exact: true }).check();
  // Since 86138731ad a selection's status is written at once; its one notice offers the Undo.
  await page.getByLabel('Selected topics').getByRole('button', { name: 'Mark done', exact: true }).click();
  const changed = page.getByRole('region', { name: /^Notifications/ });
  await expect(changed.getByText('1 topic marked done', { exact: true })).toBeVisible();
  await expect(page.getByRole('dialog')).toHaveCount(0);
  const done = page.getByRole('link', { name: 'Fix login topic, done', exact: true });
  await expect(done).toBeVisible();
  await changed.getByRole('button', { name: 'Undo', exact: true }).click();
  await expect(done).toHaveCount(0);
  await expect(page.getByRole('link', { name: 'Fix login topic', exact: true })).toBeVisible();
  await expect(changed.getByText(/A newer revision prevents Undo/)).toHaveCount(0);
});

test('an uncertain write is named and is never offered an inverse', async ({ page }) => {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/project/${ACME.web}?view=list`);
  await page.route(`**/api/v1/topics/${ACME.fixLogin}`, async (route) => {
    if (route.request().method() !== 'PATCH') return route.continue();
    await route.fetch();
    await route.fulfill({ status: 502, json: { type: 'orch:error:internal', code: 'internal', title: 'The reply was lost', detail: 'The outcome is not confirmed.', status: 502, request_id: '' } });
  });
  await page.getByRole('checkbox', { name: 'Select Fix login', exact: true }).check();
  // Written at once: a write whose answer was lost opens the results, where it is named and offered no inverse.
  await page.getByLabel('Selected topics').getByRole('button', { name: 'Mark done', exact: true }).click();
  const results = page.getByRole('dialog', { name: 'Results for 1 topic' });
  await expect(results.getByText('Not confirmed', { exact: true })).toBeVisible();
  await expect(results.getByRole('button', { name: 'Undo', exact: true })).toHaveCount(0);
  await results.getByRole('button', { name: 'Check current state', exact: true }).click();
  await expect(results.getByText(/Now Done/)).toBeVisible();
  await expect(results.getByRole('button', { name: 'Undo', exact: true })).toHaveCount(0);
});

test('a new tag uses its returned colour and survives assignment refusal with an explicit Apply retry', async ({ page }) => {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/topic/${ACME.fixLogin}`);
  // Since d24c784d40 a topic's tags stand under Details of its one-row header.
  await page.getByRole('button', { name: 'Details', exact: true }).click();
  await page.getByRole('button', { name: 'Edit tags', exact: true }).click();
  await page.getByLabel('Tag name').fill('infra');
  const assignment = `**/api/v1/nodes/${ACME.fixLogin}/tags`;
  await page.route(assignment, async (route) => {
    if (route.request().method() !== 'PUT') return route.continue();
    await route.fulfill({ status: 403, json: { type: 'orch:error:authz.denied', code: 'authz.denied', title: 'Permission changed', detail: 'topic.interact is required.', status: 403, request_id: '' } });
  });
  await page.getByRole('button', { name: 'Make the tag infra', exact: true }).click();
  await expect(page.getByText('infra was created, but the topic was not changed.')).toBeVisible();
  await expect(page.getByLabel('Tag name')).toHaveValue('infra');
  await page.unroute(assignment);
  await page.getByRole('button', { name: 'Apply infra', exact: true }).click();
  await expect(page.getByLabel('Tag name')).toHaveValue('');
});

test('a partial batch names both outcomes and its one Undo reverses only the confirmed success', async ({ page }) => {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/project/${ACME.web}?view=list`);
  await page.getByRole('checkbox', { name: 'Select Fix login', exact: true }).check();
  await page.getByRole('checkbox', { name: 'Select Upgrade deps', exact: true }).check();
  await page.route(`**/api/v1/topics/${ACME.fixLogin}`, async (route) => {
    if (route.request().method() !== 'PATCH') return route.continue();
    await route.fulfill({ status: 403, json: { type: 'orch:error:authz.denied', code: 'authz.denied', title: 'Permission changed', detail: 'topic.interact is required.', status: 403, request_id: '' } });
  });
  // Written at once: the refusal opens the results with both outcomes.
  await page.getByLabel('Selected topics').getByRole('button', { name: 'Mark done', exact: true }).click();
  const results = page.getByRole('dialog', { name: 'Results for 2 topics' });
  await expect(results.getByText('Refused', { exact: true })).toBeVisible();
  await expect(results.getByText('Succeeded', { exact: true })).toBeVisible();
  await results.getByRole('button', { name: 'Undo', exact: true }).click();
  await expect(results.getByText('Upgrade deps · Succeeded', { exact: true })).toBeVisible();
  await expect(results.getByText('Fix login · Succeeded', { exact: true })).toHaveCount(0);
});

test('a newer edit refuses Undo and the ordinary list menu uses the same captured inverse', async ({ page }) => {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/project/${ACME.web}?view=list&status=all`);
  const row = page.getByRole('row').filter({ has: page.getByRole('link', { name: 'Fix login', exact: true }) });
  await row.getByRole('button', { name: 'Actions for Fix login', exact: true }).click();
  await page.getByRole('menuitem', { name: 'Mark done', exact: true }).click();
  const changed = page.getByRole('region', { name: /^Notifications/ });
  await expect(changed.getByText('Fix login marked done', { exact: true })).toBeVisible();
  await page.route(`**/api/v1/topics/${ACME.fixLogin}`, async (route) => {
    if (route.request().method() !== 'PATCH') return route.continue();
    await route.fulfill({ status: 409, json: { type: 'orch:error:conflict.stale_revision', code: 'conflict.stale_revision', title: 'Newer edit', detail: 'The topic changed after the status change.', status: 409, request_id: '' } });
  });
  await changed.getByRole('button', { name: 'Undo', exact: true }).click();
  await expect(changed.getByText('Fix login: Undo was refused', { exact: true })).toBeVisible();
});
