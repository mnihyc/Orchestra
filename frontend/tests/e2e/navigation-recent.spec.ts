/** The shipping workbench carries Recent scope, reveals rows, slides hidden bars and retains tab pins. */
import { expect, type Page, type Request, test } from '@playwright/test';
import { writeFile } from 'node:fs/promises';
import { ACME, PEOPLE, bodySent, configureThread, emit, scenario, signIn } from './support.ts';
import { recordedConversation } from '../doubles/recorded-conversation.ts';
import { DOCS } from './documents-support.ts';
import { restAtEdge, showHiddenBarsOnHover } from './workbench-support.ts';

test.beforeEach(async () => { await scenario(); });

async function navigation(page: Page, width: number) {
  const bar = page.locator('[data-workbench-bar="left"]:visible');
  if (width === 400) {
    const control = page.locator('[data-container-choice="left:navigation"]');
    await expect(control).toBeVisible();
    if (!await bar.isVisible()) await control.click();
  } else {
    const control = page.getByRole('button', { name: 'Left bar', exact: true });
    await expect(control).toBeVisible();
    if (await control.getAttribute('aria-pressed') !== 'true') await control.click();
  }
  await expect(bar).toBeVisible();
  return bar;
}
async function shot(page: Page, name: string) {
  const directory = process.env.ORCH_NAV_SCREEN_DIR;
  if (directory !== undefined) await page.screenshot({ path: `${directory}/${name}.png` });
}

for (const width of [1440, 400]) for (const theme of ['light', 'dark'] as const) {
  test(`Recent and the wide table keep the same beginning at ${width}/${theme}`, async ({ page }) => {
    await page.setViewportSize({ width, height: 1000 });
    await page.emulateMedia({ colorScheme: theme });
    await signIn(page, PEOPLE.vera);
    if (width === 1440) await showHiddenBarsOnHover(page);
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    await page.goto(`/thread/${ACME.mainThread}`);
    await expect(page.locator('[data-workbench-chrome]')).toBeAttached();
    let bar = await navigation(page, width);
    await expect(bar.locator(`[data-tree-row="${ACME.mainThread}"]`)).toBeVisible();
    const requests: string[] = [];
    page.on('request', (request) => { if (request.method() === 'GET' && new URL(request.url()).pathname === '/api/v1/everything') requests.push(request.url()); });
    await bar.getByRole('group', { name: 'Navigation view' }).getByRole('button', { name: 'Recent', exact: true }).click();
    const recentRow = bar.locator(`[data-tree-row="thread:${ACME.mainThread}"]`);
    await expect(recentRow).toBeVisible();
    const barBounds = await bar.boundingBox();
    const orderBounds = await bar.getByRole('combobox', { name: 'Recent order' }).boundingBox();
    if (barBounds === null || orderBounds === null) throw new Error('The visible bar needs its order control');
    expect(orderBounds.x).toBeGreaterThanOrEqual(barBounds.x);
    expect(orderBounds.x + orderBounds.width).toBeLessThanOrEqual(barBounds.x + barBounds.width);
    const cold = requests.length;
    expect(cold).toBe(1);
    await expect(bar.getByRole('heading', { name: 'Today', exact: true })).toBeVisible();
    await shot(page, `navigation-${width}-${theme}-recent`);
    await bar.getByRole('group', { name: 'Navigation view' }).getByRole('button', { name: 'Tree', exact: true }).click();
    await bar.getByRole('group', { name: 'Navigation view' }).getByRole('button', { name: 'Recent', exact: true }).click();
    await expect(recentRow).toBeVisible();
    const warm = requests.length - cold;
    expect(warm).toBeLessThanOrEqual(1);
    await bar.getByRole('combobox', { name: 'Recent order' }).click();
    await page.getByRole('option', { name: 'Active', exact: true }).click();
    await expect(recentRow).toBeVisible();
    await expect(bar.getByRole('combobox', { name: 'Recent order' })).toHaveText('Active');
    await recentRow.hover();
    await recentRow.locator('button[data-action="actions"]').click();
    await page.getByRole('menuitem', { name: 'Show in tree', exact: true }).click();
    await expect(bar.getByRole('group', { name: 'Navigation view' }).getByRole('button', { name: 'Tree', exact: true })).toHaveAttribute('aria-pressed', 'true');
    await expect(bar.locator(`[data-tree-row="${ACME.mainThread}"]`)).toBeFocused();
    const web = bar.locator(`[data-tree-row="${ACME.web}"]`);
    await web.hover(); await web.locator('button[data-action="actions"]').click();
    await page.getByRole('menuitem', { name: 'Show only this', exact: true }).click();
    await expect(bar.locator('[data-tree-begins]')).toHaveAttribute('data-tree-begins', ACME.web);
    await bar.getByRole('group', { name: 'Navigation view' }).getByRole('button', { name: 'Recent', exact: true }).click();
    await expect(recentRow).toBeVisible();
    // The Projects menu, rather than any row's menu, carries this complete listing state.
    await bar.getByRole('button', { name: 'View options', exact: true }).click();
    await page.getByRole('menuitem', { name: 'Open in Everything', exact: true }).click();
    await expect(page).toHaveURL(/\/everything\?/);
    const address = new URL(page.url());
    expect(address.searchParams.get('parent')).toBe(ACME.web);
    expect(address.searchParams.get('arrangement')).toBe('recent');
    expect(address.searchParams.get('order')).toBe('active');
    const table = page.getByRole('treegrid', { name: 'Everything I can see' });
    if (width === 400) {
      const close = page.getByRole('dialog', { name: 'Navigation', exact: true }).getByRole('button', { name: 'Close', exact: true });
      await expect(table.or(close).first()).toBeVisible();
      if (await close.isVisible()) await close.click();
    }
    await expect(table.locator(`a[href="/thread/${ACME.mainThread}"]`)).toBeVisible();
    await expect(table.getByRole('link', { name: /Baseline/ })).toHaveCount(0);
    if (width === 1440) {
      const first = table.locator('[data-everything-row]').first();
      const bounds = await first.boundingBox();
      expect(bounds?.height).toBeLessThanOrEqual(40);
      // The name link uses the current 28px small control line height.
      expect(await table.getByRole('link').first().evaluate((element) => element.getBoundingClientRect().height)).toBeLessThanOrEqual(28);
      const heading = page.locator('[data-workbench-bar="right"] [data-section-header]').first();
      await expect(heading).toBeVisible();
      expect((await heading.boundingBox())?.height).toBe(40);
    }
    await expect(page.locator('[data-main-area]').getByRole('combobox', { name: 'Recent order' })).toHaveText('Active');
    const mainPane = page.locator('[data-main-area]');
    const readsBeforeSelection = requests.length;
    await mainPane.getByRole('button', { name: 'Select', exact: true }).click();
    const ticks = table.getByRole('checkbox');
    await expect(ticks.nth(1)).toBeVisible();
    await ticks.nth(0).click(); await ticks.nth(1).click();
    await expect(mainPane.getByText('2 selected', { exact: true })).toBeVisible();
    await table.getByRole('button', { name: 'All', exact: true }).click();
    await expect(mainPane.getByText(`${await ticks.count()} selected`, { exact: true })).toBeVisible();
    expect(requests.length).toBe(readsBeforeSelection);
    await shot(page, `navigation-${width}-${theme}-selection`);
    await mainPane.getByRole('button', { name: 'Select', exact: true }).click();
    await expect(table.getByRole('checkbox')).toHaveCount(0);
    expect(requests.filter((url) => new URL(url).searchParams.get('recent') === 'active').every((url) => new URL(url).searchParams.has('parent'))).toBe(true);
    await shot(page, `navigation-${width}-${theme}-everything`);
    await page.reload();
    await expect(page.locator('[data-main-area]').getByRole('combobox', { name: 'Recent order' })).toHaveText('Active');
    expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
    const figures = JSON.stringify({ cold, warm, total: requests.length, requests }, null, 2);
    await test.info().attach('listing-requests', { body: figures, contentType: 'application/json' });
    const directory = process.env.ORCH_NAV_SCREEN_DIR;
    if (directory !== undefined) await writeFile(`${directory}/navigation-${width}-${theme}-requests.json`, figures);
    if (width === 1440) {
      bar = await navigation(page, width);
      const main = page.locator('[data-main-area]');
      const toggle = page.getByRole('button', { name: 'Left bar', exact: true });
      await toggle.click(); await expect(bar).toHaveCount(0);
      const before = await main.boundingBox();
      await restAtEdge(page, 'left');
      const floating = page.getByRole('dialog', { name: 'Left bar', exact: true });
      await expect(floating).toBeVisible();
      expect((await main.boundingBox())?.width).toBe(before?.width);
      await shot(page, `navigation-${width}-${theme}-floating`);
      await floating.getByRole('button', { name: 'Keep open as a bar' }).click();
      await expect(floating).toHaveCount(0); await expect(bar).toBeVisible();
      await toggle.click();
      await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
      await toggle.press('Control+\\');
      await expect(bar).toBeVisible();
      await expect(floating).toHaveCount(0);
      await toggle.press('Control+\\');
      await expect(bar).toHaveCount(0);
      await restAtEdge(page, 'left');
      await expect(floating).toBeVisible();
      expect(await floating.evaluate((element) => getComputedStyle(element).animationName)).toBe('none');
      await page.keyboard.press('Escape');
      await expect(floating).toHaveCount(0);
      await expect(toggle).toBeFocused();
      const prior = page.locator('[data-main-area] [role="tab"]').first();
      await prior.click({ button: 'right' });
      await page.getByRole('menuitem', { name: 'Pin', exact: true }).click();
      const tab = page.getByRole('tab', { name: 'Everything', exact: true });
      await tab.click({ button: 'right' });
      await page.getByRole('menuitem', { name: 'Pin', exact: true }).click();
      await expect(tab.locator('..').locator('[data-pinned]')).toHaveCount(1);
      const first = page.locator('[data-main-area] [role="tab"]').first();
      const from = await tab.boundingBox(), to = await first.boundingBox();
      if (from === null || to === null) throw new Error('Both pinned tabs must be visible to reorder');
      await page.mouse.move(from.x + from.width / 2, from.y + from.height / 2);
      await page.mouse.down();
      await page.mouse.move(from.x + from.width / 2 + 16, from.y + from.height / 2);
      await expect(page.locator('[id^="DndLiveRegion"]')).toHaveText('Picked up Everything.');
      await page.mouse.move(to.x + to.width / 2, to.y + to.height / 2, { steps: 20 });
      await page.mouse.up();
      await expect(page.locator('[data-main-area] [role="tab"]').first()).toHaveText('Everything');
      await page.reload();
      await expect(page.getByRole('tab', { name: 'Everything', exact: true }).locator('..').locator('[data-pinned]')).toHaveCount(1);
      await shot(page, `navigation-${width}-${theme}-pinned`);
    }
  });
}

/** The reads of the Recent list among the requests of a phase: those asked on their own and those carried in a document's opening request. */
function recentListReads(requests: string[]): string[] {
  return requests.flatMap((request) => {
    const [method = '', target = ''] = request.split(' ');
    const url = new URL(target, 'http://page.invalid');
    const reads = method === 'POST' && url.pathname === '/api/v1/auth/session/open' ? url.searchParams.getAll('read')
      : method === 'GET' ? [`${url.pathname.replace(/^\/api\/v1/u, '')}${url.search}`] : [];
    return reads.filter((read) => read.startsWith('/everything?') && new URLSearchParams(read.slice(read.indexOf('?'))).get('recent') === 'opened');
  });
}

test('Recent reports cold and warm frame reads against the shared opening goals without per-row reads', async ({ page }) => {
  await configureThread(ACME.mainThread, { reset: true });
  await emit(ACME.mainThread, recordedConversation());
  await page.setViewportSize({ width: 1440, height: 1000 });
  await signIn(page);
  await page.goto(`/thread/${ACME.mainThread}`);
  // The recorded conversation's two turns are drawn: each turn's Restore stands before its message and on its answer's
  // toolbar (11a118ceae), two to a turn.
  await expect(page.locator('[data-restore-turn]')).toHaveCount(4);
  await expect(page.locator('[data-main-area]').getByRole('heading', { name: 'Main thread', exact: true })).toBeVisible();
  const counts: Record<string, string[]> = {};
  const warmSummaries: Request[] = [];
  let phase = '';
  page.on('request', (request) => {
    const url = new URL(request.url());
    if (phase !== '' && url.pathname.startsWith('/api/v1/') && url.pathname !== '/api/v1/ws') (counts[phase] ??= []).push(`${request.method()} ${url.pathname}${url.search}`);
    if (phase === 'recent-warm' && request.method() === 'POST' && url.pathname === '/api/v1/summaries/batch') warmSummaries.push(request);
  });
  for (const arrangement of ['tree', 'recent'] as const) {
    let bar = await navigation(page, 1440);
    await bar.getByRole('group', { name: 'Navigation view' }).getByRole('button', { name: arrangement === 'tree' ? 'Tree' : 'Recent', exact: true }).click();
    await page.waitForLoadState('networkidle');
    phase = `${arrangement}-cold`;
    counts[phase] = [];
    await page.reload();
    await expect(page.locator('[data-restore-turn]')).toHaveCount(4);
    await expect(page.locator('[data-main-area]').getByRole('heading', { name: 'Main thread', exact: true })).toBeVisible();
    bar = await navigation(page, 1440);
    await expect(bar.getByRole('group', { name: 'Navigation view' }).getByRole('button', { name: arrangement === 'tree' ? 'Tree' : 'Recent', exact: true })).toHaveAttribute('aria-pressed', 'true');
    await page.waitForLoadState('networkidle');
    phase = '';
    await page.getByRole('navigation', { name: 'Orgs and your own places' }).getByRole('link', { name: 'Everything', exact: true }).click();
    await expect(page.locator('[data-main-area]').getByRole('heading', { name: 'Everything', exact: true })).toBeVisible();
    await page.waitForLoadState('networkidle');
    phase = `${arrangement}-warm`;
    counts[phase] = [];
    await bar.locator(`a[href="/thread/${ACME.mainThread}"]`).click();
    await expect(page.locator('[data-main-area]').getByRole('heading', { name: 'Main thread', exact: true })).toBeVisible();
    await page.waitForLoadState('networkidle');
    phase = '';
  }
  // Warm frame data is reused. Summary snapshots revalidate when their sole readers remount.
  const goals = { cold: 8, warm: 0 };
  const summary = Object.fromEntries(Object.entries(counts).map(([key, requests]) => [key, { total: requests.length, requests }]));
  const figures = JSON.stringify({ goals, summary }, null, 2);
  const directory = process.env.ORCH_NAV_SCREEN_DIR;
  if (directory !== undefined) await writeFile(`${directory}/navigation-frame-requests.json`, figures);
  await test.info().attach('frame-requests', { body: figures, contentType: 'application/json' });
  expect(counts['recent-cold']?.length, figures).toBeLessThanOrEqual(goals.cold);
  // The Recent list is read once by a cold document, asked on its own or carried in the document's opening request (the reads the device
  // keeps for the address are asked with the session, `api/openingPlan.ts`); what the opening carries depends on how long the previous
  // openings of the address were still asking, so the case counts the reads and not the way they were sent.
  expect(recentListReads(counts['recent-cold'] ?? [])).toHaveLength(1);
  // A thread asks for the state of its environment as its opening names it, and a live answer is read again whenever its page is shown
  // (a756c0b338, the 'shown' policy of api/freshness.ts): one such read, and nothing else but the summaries, on returning to the thread.
  const warmReads = (counts['recent-warm'] ?? []).filter((read) => read !== 'POST /api/v1/summaries/batch');
  expect(warmReads.filter((read) => !/^GET \/api\/v1\/environments\/[^/]+\/sync$/u.test(read))).toHaveLength(goals.warm);
  expect(warmReads.length).toBeLessThanOrEqual(goals.warm + 1);
  const targets = (await Promise.all(warmSummaries.map(async (request) =>
    (await bodySent(request) as { targets: { kind: string; id: string }[] }).targets,
  ))).flat();
  // The thread's chat has no messages here, and an empty chat has no catch-up or title read (100f0df464, 40ab12d0ba): the thread's own summary is
  // the one snapshot that revalidates when its reader remounts.
  expect(targets.map((target) => target.kind).sort()).toEqual(['thread']);
  expect(targets.find((target) => target.kind === 'thread')?.id).toBe(ACME.mainThread);
  for (const request of [...(counts['recent-cold'] ?? []), ...(counts['recent-warm'] ?? [])]) {
    const thread = /^GET \/api\/v1\/threads\/([^/]+)/.exec(request)?.[1];
    if (thread !== undefined) expect(thread).toBe(ACME.mainThread);
  }
});

for (const width of [1440, 400]) for (const theme of ['light', 'dark'] as const) {
  test(`shared page rhythm leaves neighbouring screens readable at ${width}/${theme}`, async ({ page }) => {
    await page.setViewportSize({ width, height: 1000 }); await page.emulateMedia({ colorScheme: theme });
    await signIn(page);
    for (const [name, href] of [['settings', '/settings/interface'], ['inbox', '/inbox'], ['environments', '/resources/environments'], ['document', `/doc/${DOCS.notes}`]] as const) {
      await page.goto(href);
      const main = page.locator('[data-main-area]');
      if (name === 'document') {
        const article = main.locator(`article[data-document="${DOCS.notes}"]`);
        await expect(article).toBeVisible();
        await expect(article.getByRole('textbox', { name: 'Title', exact: true })).toHaveText('Notes from the canary');
        await expect(article.getByRole('textbox', { name: 'Document text', exact: true })).toBeVisible();
      } else await expect(main.getByRole('heading', { level: 1 }).first()).toBeVisible();
      await page.waitForLoadState('networkidle');
      expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
      await shot(page, `rhythm-${width}-${theme}-${name}`);
    }
  });
}
