/** What an act waits for, counted in stages over a 200 ms line (the owner's bar: every page and act within a second at 200 ms). The built
 * application is served by an HTTP/1.1 edge that holds each answer for the round trip. What an act's requests do not wait for is
 * shown by holding one answer for a second and a half longer: a request that waits for it is asked after it, any other before. */
import { expect, test, type Page } from '@playwright/test';

import { ACME, mainArea, scenario, signIn } from './support.ts';
import { startDialog } from './start-support.ts';
import { afterPress, markedAfterPress, quiet, recordPress } from './stages.ts';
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

/** Makes a thread from the topic's New thread dialog over the long line, with the answers `held` takes held for a second and a half longer,
 * and gives what the new page asked and when (the milliseconds after the press), once it has had time to ask it all. */
async function newThreadAct(page: Page, baseURL: string, held: (path: string) => number) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await signIn(page);
  const edge = await slowEdge(baseURL, ROUND_TRIP_MS, held);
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
    await quiet(page);
    const { content, exchanges } = await afterPress(page, /^\/thread\//);
    // When the new thread's tab was opened: from then on its page's own reads are asked.
    const tabOpened = await markedAfterPress(page, 'orch/tab/opened');
    process.stdout.write(`New thread: content ${content} ms, tab opened ${String(tabOpened)} ms; ${JSON.stringify(exchanges.map((one) => `${one.stage}: ${one.asked}-${one.end} ${one.path}`))}\n`);
    return { content, exchanges, tabOpened };
  } finally { await edge.close(); }
}

/** An opening, by the path the page asked (below the API's own) and by the path the edge saw. */
const isOpening = (path: string) => /^\/threads\/[^/?]+\/opening/.test(path);
const holdOpening = (path: string) => /^\/api\/v1\/threads\/[^/]+\/opening$/.test(path) ? HELD_MS : 0;

test('a thread just made asks the state of its environment beside its opening, not after it', async ({ page, baseURL }) => {
  if (baseURL === undefined) throw new Error('The long-line case requires the owned fake-API test server.');
  // The opening is slow to answer: what does not wait for it is asked while it is on its way.
  const { exchanges } = await newThreadAct(page, baseURL, holdOpening);
  const opening = exchanges.find((one) => isOpening(one.path));
  const environment = exchanges.find((one) => /^\/environments\/[^/?]+\/sync/.test(one.path));
  expect(opening).toBeDefined(); expect(environment).toBeDefined();
  // The creation says which environment the thread runs in: asking for its state does not wait for the opening's answer to name it.
  expect(environment!.asked, JSON.stringify(exchanges)).toBeLessThan(opening!.end);
});

test('a thread just made takes its model choices, limits and draft from its opening, and asks for none of them', async ({ page, baseURL }) => {
  if (baseURL === undefined) throw new Error('The long-line case requires the owned fake-API test server.');
  // The opening carries all three (`ThreadOpening`); a read of the same things that waits for nobody is asked beside it, in the same stage, for nothing.
  const { exchanges } = await newThreadAct(page, baseURL, holdOpening);
  expect(exchanges.find((one) => isOpening(one.path))).toBeDefined();
  expect(exchanges.filter((one) => /^\/threads\/[^/?]+\/(?:parameters|limits|draft)/.test(one.path)), JSON.stringify(exchanges)).toEqual([]);
  // What they feed is drawn from the opening: the composer's approval chip names its mode once the opening has come.
  await expect(page.getByRole('button', { name: /^Approval mode:/ })).toBeEnabled();
});

test('a thread just made asks the left bar for its place and the page for its first reads with its opening, none after it', async ({ page, baseURL }) => {
  if (baseURL === undefined) throw new Error('The long-line case requires the owned fake-API test server.');
  const { content, exchanges } = await newThreadAct(page, baseURL, holdOpening);
  const opening = exchanges.find((one) => isOpening(one.path));
  expect(opening).toBeDefined();
  // The reads of the new page: its permissions, its chat, its environment, and the places of the left bar the thread lies in (what lies in its
  // topic, and the documents beside it). Every one of them is asked while the opening is on its way: none waits for what the opening says.
  const reads = { permissions: /^\/nodes\/[^/?]+\/permissions/, chat: /^\/nodes\/[^/?]+\/chat-opening/, environment: /^\/environments\/[^/?]+\/sync/,
    tree: /^\/orgs\/[^/?]+\/tree/, documents: /^\/nodes\/[^/?]+\/document-pages/ };
  for (const [name, pattern] of Object.entries(reads)) {
    const read = exchanges.find((one) => pattern.test(one.path));
    expect(read, `${name} was not asked: ${JSON.stringify(exchanges)}`).toBeDefined();
    expect(read!.asked, `${name} waited for the opening: ${JSON.stringify(exchanges)}`).toBeLessThan(opening!.end);
  }
  // And the content comes when the opening is in, not a round trip after it.
  expect(content - opening!.end, JSON.stringify(exchanges)).toBeLessThan(ROUND_TRIP_MS * 2);
});

test('a thread just made has its opening asked as its creation is answered, before its page is opened', async ({ page, baseURL }) => {
  if (baseURL === undefined) throw new Error('The long-line case requires the owned fake-API test server.');
  const { exchanges, tabOpened } = await newThreadAct(page, baseURL, holdOpening);
  const creation = exchanges.find((one) => /^\/topics\/[^/?]+\/threads/.test(one.path)), opening = exchanges.find((one) => isOpening(one.path));
  expect(creation).toBeDefined(); expect(opening).toBeDefined(); expect(tabOpened).not.toBeNull();
  // The creation's answer starts a long stretch of the main thread: the dialog goes off the page, the route is entered, the new screen is drawn. The
  // opening is the page's whole first wait, and does not wait for any of it: it is asked before the new thread's tab is opened.
  expect(opening!.asked, JSON.stringify(exchanges)).toBeLessThan(tabOpened!);
  // And it is the answer of that one request that the page takes: it is asked once.
  expect(exchanges.filter((one) => isOpening(one.path))).toHaveLength(1);
});
