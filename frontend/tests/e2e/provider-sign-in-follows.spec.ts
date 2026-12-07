/** A provider whose program loses its sign-in and gets it back is followed on the open pages, with nothing clicked: the Providers list, the provider's own page and the thread that runs on it. */
import { expect, test } from '@playwright/test';

import { ACME, RUNS_ON } from '../doubles/fixtures.ts';
import { PEOPLE, scenario, signIn } from './support.ts';

const DOUBLE = `http://127.0.0.1:${process.env.ORCH_DOUBLE_PORT ?? '31871'}`;
const PROVIDER = RUNS_ON.claudeSubscription;

async function resourceControl(path: string, body: unknown = {}): Promise<void> {
  const response = await fetch(`${DOUBLE}/__double/resources${path}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  if (!response.ok) throw new Error(`the fake API refused ${path}: ${response.status}`);
}

test.beforeEach(async () => { await scenario(); });

for (const view of [{ name: 'wide-light', size: { width: 1440, height: 900 }, theme: 'light' as const }, { name: 'narrow-dark', size: { width: 400, height: 860 }, theme: 'dark' as const }]) {
  test(`the Providers list and the provider's page follow its sign-in lost and found (${view.name})`, async ({ page }) => {
    await page.setViewportSize(view.size);
    await page.emulateMedia({ colorScheme: view.theme });
    await signIn(page, PEOPLE.ada);
    await page.goto('/resources/providers');
    const row = page.getByRole('row', { name: /Claude subscription/ });
    await expect(row).toBeVisible();
    await expect(row).not.toContainText('Needs setup');
    const reads: string[] = [];
    page.on('request', (request) => { if (request.method() === 'GET' && new URL(request.url()).pathname.startsWith('/api/v1/providers')) reads.push(new URL(request.url()).pathname); });
    await resourceControl('/provider-status', { id: PROVIDER, status: 'needs_setup', detail: 'nothing is signed in there' });
    await expect(row).toContainText('Needs setup');
    // Only what changed is read again: one provider, not every list.
    expect(reads.length).toBeLessThanOrEqual(2);
    await resourceControl('/provider-status', { id: PROVIDER, status: 'ready', detail: null });
    await expect(row).not.toContainText('Needs setup');
  });
}

for (const view of [{ name: 'wide-light', size: { width: 1440, height: 900 }, theme: 'light' as const }, { name: 'narrow-dark', size: { width: 400, height: 860 }, theme: 'dark' as const }]) {
  test(`a thread says its provider is not signed in, keeps what is sent, and says it is back (${view.name})`, async ({ page }) => {
    await page.setViewportSize(view.size);
    await page.emulateMedia({ colorScheme: view.theme });
    await signIn(page, PEOPLE.ada);
    await resourceControl('/provider-status', { id: PROVIDER, status: 'ready', detail: null });
    await page.goto(`/thread/${ACME.idleThread}`);
    await expect(page.locator('[data-thread-dock]')).toBeVisible();
    await expect(page.locator('[data-provider-standing]')).toHaveCount(0);
    await resourceControl('/provider-status', { id: PROVIDER, status: 'needs_setup', detail: 'nothing is signed in there' });
    const line = page.locator('[data-provider-standing="signed_out"]');
    await expect(line).toContainText('Claude subscription is not signed in on');
    await expect(line).toContainText('Messages are kept until it is.');
    await expect(line.getByRole('button', { name: 'Switch provider…' })).toBeVisible();
    await resourceControl('/provider-status', { id: PROVIDER, status: 'error', detail: 'The vendor refused the provider\'s sign-in or key.' });
    const refused = page.locator('[data-provider-standing="refused"]');
    await expect(refused).toContainText("Claude subscription's sign-in was refused.");
    await expect(refused.getByRole('button', { name: 'Check sign-in' })).toBeVisible();
    await resourceControl('/provider-status', { id: PROVIDER, status: 'ready', detail: null });
    await expect(page.locator('[data-provider-standing]')).toHaveCount(0);
    await expect(page.locator('[data-provider-back]')).toHaveText('Claude subscription is back');
    // It leaves by itself after ten seconds.
    await expect(page.locator('[data-provider-back]')).toHaveCount(0, { timeout: 15_000 });
  });
}
