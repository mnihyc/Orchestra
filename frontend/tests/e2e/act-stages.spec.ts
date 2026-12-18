/** What an act waits for, counted in stages over a 200 ms line (the owner's bar: every page and act within a second at 200 ms). The built
 * application is served by an HTTP/1.1 edge that holds each answer for the round trip. What an act's requests do not wait for is
 * shown by holding one answer for a second and a half longer: a request that waits for it is asked after it, any other before. */
import { expect, test } from '@playwright/test';

import { ACME, mainArea, scenario, signIn } from './support.ts';
import { startDialog } from './start-support.ts';
import { afterPress, recordPress } from './stages.ts';
import { slowEdge } from './slow-edge.ts';

const ROUND_TRIP_MS = 200;
const HELD_MS = 1_500;

test.beforeEach(async () => { await scenario(); });

test('Providers from a topic asks its reads, with its code, in one stage', async ({ page, baseURL }) => {
  if (baseURL === undefined) throw new Error('The long-line case requires the owned fake-API test server.');
  await page.setViewportSize({ width: 1440, height: 900 });
  await signIn(page);
  // From the press on, the screen's code and words arrive late: what does not wait for them is asked while they are on their way.
  let late = false;
  const edge = await slowEdge(baseURL, ROUND_TRIP_MS, (path) => late && /^\/assets\/(?:providers-|words\/)/.test(path) ? HELD_MS : 0);
  try {
    await page.goto(`${edge.origin}/topic/${ACME.fixLogin}`);
    await expect(page.locator(`[data-page-content][data-page-address^="/topic/${ACME.fixLogin}"]`)).toBeVisible();
    await page.getByRole('button', { name: 'Resource navigation' }).click();
    const kinds = page.getByRole('navigation', { name: 'Resource navigation', exact: true }).getByRole('tree', { name: 'Kinds of resource and what each holds' });
    await expect(kinds.getByRole('treeitem')).toHaveCount(10);
    await page.waitForLoadState('networkidle');
    await recordPress(page);
    late = true;
    await kinds.getByRole('treeitem', { name: /^Providers/ }).click();
    const { content, exchanges } = await afterPress(page, /^\/resources\/providers/);
    process.stdout.write(`Providers from a topic: content ${content} ms; ${JSON.stringify(exchanges.map((one) => `${one.stage}: ${one.asked}-${one.end} ${one.path}`))}\n`);
    const code = exchanges.find((one) => one.path.startsWith('/assets/providers-'));
    const reads = exchanges.filter((one) => /^\/(?:everything|harness-kinds)\b/.test(one.path));
    expect(code).toBeDefined(); expect(reads).toHaveLength(2);
    // The list and the agent programs it names are asked at the press, with the screen's code: not once the code has come.
    for (const read of reads) expect(read.asked, JSON.stringify(exchanges)).toBeLessThan(code!.end);
  } finally { await edge.close(); }
});

test('a thread just made asks the state of its environment beside its opening, not after it', async ({ page, baseURL }) => {
  if (baseURL === undefined) throw new Error('The long-line case requires the owned fake-API test server.');
  await page.setViewportSize({ width: 1440, height: 900 });
  await signIn(page);
  // The opening is slow to answer: what does not wait for it is asked while it is on its way.
  const edge = await slowEdge(baseURL, ROUND_TRIP_MS, (path) => /^\/api\/v1\/threads\/[^/]+\/opening$/.test(path) ? HELD_MS : 0);
  try {
    await page.goto(`${edge.origin}/topic/${ACME.fixLogin}`);
    await mainArea(page).getByRole('tab', { name: /^Threads/ }).click();
    await page.getByRole('tabpanel', { name: /^Threads/ }).getByRole('button', { name: 'New thread', exact: true }).click();
    const dialog = startDialog(page);
    await expect(dialog.getByRole('button', { name: 'Create thread' })).toBeEnabled();
    await dialog.getByRole('button', { name: 'Options', exact: true }).click();
    await dialog.getByRole('textbox', { name: 'First message' }).fill('Say OK.');
    await page.waitForLoadState('networkidle');
    await recordPress(page);
    await dialog.getByRole('button', { name: 'Create thread' }).click();
    await afterPress(page, /^\/thread\//);
    await page.waitForLoadState('networkidle');
    // Everything the new page asked, with the stage of each, once it has had time to ask it all.
    const { content, exchanges } = await afterPress(page, /^\/thread\//);
    process.stdout.write(`New thread: content ${content} ms; ${JSON.stringify(exchanges.map((one) => `${one.stage}: ${one.asked}-${one.end} ${one.path}`))}\n`);
    const opening = exchanges.find((one) => /^\/threads\/[^/?]+\/opening/.test(one.path));
    const environment = exchanges.find((one) => /^\/environments\/[^/?]+\/sync/.test(one.path));
    expect(opening).toBeDefined(); expect(environment).toBeDefined();
    // The creation says which environment the thread runs in: asking for its state does not wait for the opening's answer to name it.
    expect(environment!.asked, JSON.stringify(exchanges)).toBeLessThan(opening!.end);
  } finally { await edge.close(); }
});
