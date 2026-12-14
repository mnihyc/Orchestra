/** What the New thread dialog, Create and Send ask of the server: at most the choice form once and the full entry of the chosen provider once, nothing after Create for the thread's choices, and one request for Send. */
import { expect, type Page, test } from '@playwright/test';

import { ACME, PEOPLE, scenario, signIn, mainArea } from './support.ts';

test.beforeEach(async () => {
  await scenario();
});

const dialog = (page: Page) => page.getByRole('dialog', { name: 'New thread in Fix login' });

/** Every request of the API from now on (the trees and document lists aside), as "METHOD path?query", in the order asked. */
function listen(page: Page): { mark: () => string[] } {
  const seen: string[] = [];
  let from = 0;
  page.on('request', (request) => {
    const url = new URL(request.url());
    if (url.pathname.startsWith('/api/') && !/\/(tree|document-pages)/.test(url.pathname)) seen.push(`${request.method()} ${url.pathname.replace('/api/v1', '')}${url.search}`);
  });
  return { mark: () => { const part = seen.slice(from); from = seen.length; return part; } };
}

const options = (requests: readonly string[]) => requests.filter((request) => /^GET \/nodes\/[^/]+\/binding\/options/.test(request));

test('the dialog asks the choices at most once, and the chosen provider in full at most once; Create asks them no more; Send is one request', async ({ page }) => {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/topic/${ACME.fixLogin}`);
  await mainArea(page).getByRole('tab', { name: /^Threads/ }).click();
  await expect(page.getByRole('tabpanel', { name: /^Threads/ })).toBeVisible();
  await page.waitForLoadState('networkidle');
  const log = listen(page);

  // The dialog: drawn from the whole form the page holds for the same place. Where that form is older than the status
  // freshness, the choice form and the one provider the choices rest on in full are read behind it, once each; never the
  // whole form for every provider.
  await page.getByRole('tabpanel', { name: /^Threads/ }).getByRole('button', { name: 'New thread', exact: true }).click();
  await expect(dialog(page)).toBeVisible();
  await expect(dialog(page).getByRole('button', { name: 'Create thread' })).toBeEnabled();
  await page.waitForLoadState('networkidle');
  const opening = options(log.mark());
  expect(opening.filter((request) => request.includes('detail=choice')).length).toBeLessThanOrEqual(1);
  expect(opening.filter((request) => request.includes('provider_id=')).length).toBeLessThanOrEqual(1);
  expect(opening.filter((request) => !request.includes('detail=choice') && !request.includes('provider_id='))).toEqual([]);

  // Create: the thread is made and opened, and nothing asks for the choices of a thread again.
  await dialog(page).getByRole('button', { name: 'Options', exact: true }).click();
  await dialog(page).getByRole('textbox', { name: 'First message' }).fill('Say OK.');
  log.mark();
  await dialog(page).getByRole('button', { name: 'Create thread' }).click();
  await expect(page).toHaveURL(/\/thread\//);
  const box = page.getByRole('textbox', { name: 'Message to the agent' });
  await expect(box).toBeEnabled();
  await page.waitForLoadState('networkidle');
  await page.waitForTimeout(1000);
  const made = log.mark();
  expect(made.filter((request) => request.startsWith('POST /topics/'))).toHaveLength(1);
  expect(options(made)).toEqual([]);

  // Send: one request for the message; the draft is the server's to drop with it.
  await box.fill('and one more');
  log.mark();
  await box.press('Enter');
  await expect(page.getByText('and one more')).toBeVisible();
  await page.waitForTimeout(1500);
  const sent = log.mark();
  expect(sent.filter((request) => request.startsWith('POST') && request.endsWith('/inputs'))).toHaveLength(1);
  expect(sent.filter((request) => request.endsWith('/draft') && !request.startsWith('PUT'))).toEqual([]);
});

test('a change of the approval chip is one write, and the page asks nothing again that its answer holds', async ({ page }) => {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/thread/${ACME.mainThread}`);
  const chip = page.getByRole('button', { name: /^Approval mode:/ });
  await expect(chip).toBeEnabled();
  await page.waitForLoadState('networkidle');
  const log = listen(page);
  await chip.click();
  await page.waitForLoadState('networkidle');
  log.mark();
  const before = await chip.getAttribute('aria-label');
  await page.getByRole('dialog', { name: 'Approval mode' }).getByRole('button', { name: 'Ask', exact: true }).click();
  await expect(chip).not.toHaveAttribute('aria-label', before ?? '');
  await page.waitForLoadState('networkidle');
  await page.waitForTimeout(1000);
  // The answer holds the mode and whether it is the place's default: the thread's parameters are corrected from it, not read again.
  expect(log.mark().map((request) => request.replace(/[0-9a-f-]{36}/g, '{id}'))).toEqual(['PUT /nodes/{id}/settings/approval.mode']);
});

test('the composer of a thread just made takes typing while its opening is held for two seconds', async ({ page }) => {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/topic/${ACME.fixLogin}`);
  await mainArea(page).getByRole('tab', { name: /^Threads/ }).click();
  await page.getByRole('tabpanel', { name: /^Threads/ }).getByRole('button', { name: 'New thread', exact: true }).click();
  await expect(dialog(page).getByRole('button', { name: 'Create thread' })).toBeEnabled();
  const held = { opening: 0 };
  await page.route('**/api/v1/threads/*/opening*', async (route) => {
    held.opening += 1;
    await new Promise((resolve) => setTimeout(resolve, 2000));
    await route.continue();
  });
  const answered = page.waitForResponse((response) => response.request().method() === 'POST' && /\/topics\/[^/]+\/threads$/.test(response.url()));
  await dialog(page).getByRole('button', { name: 'Create thread' }).click();
  await answered;
  const from = Date.now();
  let openingAt: number | null = null;
  page.on('response', (response) => { if (response.url().includes('/opening') && openingAt === null) openingAt = Date.now() - from; });
  const box = page.getByRole('textbox', { name: 'Message to the agent' });
  await box.fill('typed before the opening came');
  const seconds = (Date.now() - from) / 1000;
  test.info().annotations.push({ type: 'seconds from Create’s answer to typing', description: String(seconds) });
  // Typing came first: the opening, held for two seconds, had not answered.
  expect(openingAt).toBeNull();
  await expect(box).toHaveValue('typed before the opening came');
  expect(held.opening).toBeGreaterThan(0);
  // The opening arrives and replaces the row; the words typed stay.
  await expect(page.getByRole('heading', { name: 'New thread' })).toBeVisible();
  await expect(box).toHaveValue('typed before the opening came');
});
