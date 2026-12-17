/** Production frontend and real cookie restoration; endpoint bodies come unchanged from the E2E backend. */
import { expect, test, type Request } from '@playwright/test';
import { ACME, heldRequests, holdRequests, readsOfOpening, releaseRequests, scenario, signIn } from './support.ts';

const META = '/api/v1/meta';
// A document at a thread's address restores its cookie session and reads the shell's bootstrap and the thread's opening in
// one request, one line for the session and one for each read as it is ready.
const RESTORE = '/api/v1/auth/session/open';
const BOOTSTRAP = '/api/v1/me/bootstrap';
// What the fake API keeps back: the opening request before it answers, then the bootstrap read inside it.
const HOLD_RESTORE = '^POST /auth/session/open';
const HOLD_BOOTSTRAP = '^GET /me/bootstrap';
const THREAD = `/thread/${ACME.mainThread}`;
const DRAFT = `/api/v1/threads/${ACME.mainThread}/draft`;

for (const theme of ['light', 'dark'] as const) test(`cold thread admission holds its shared bootstrap through the frame handoff in ${theme}`, async ({ page }, info) => {
  await scenario();
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ colorScheme: theme });
  await signIn(page);
  await page.goto(THREAD);
  const main = page.locator('[data-main-area]');
  const composer = main.getByRole('textbox', { name: 'Message to the agent', exact: true });
  await expect(composer).toBeVisible();
  const draft = `Keep this ${theme} draft through cold admission and tab navigation.`;
  const saved = page.waitForResponse((response) => response.request().method() === 'PUT' && new URL(response.url()).pathname === DRAFT);
  await composer.fill(draft);
  expect((await saved).status()).toBe(200);
  await expect(main.locator('[data-draft-mark] [role="status"]')).toHaveCount(0);
  const address = new URL(THREAD, page.url()).href;
  // End setup's readers before collecting the cold document's traffic; the browser keeps its cookie.
  await page.goto('about:blank');

  const metaRequests: Request[] = [], bootstrapRequests: Request[] = [], restoreRequests: Request[] = [];
  const bootstrapStatuses: number[] = [], restoreStatuses: number[] = [];
  const failedRestore: Request[] = [];
  const paths: { event: string; method: string; path: string; query: string; status?: number }[] = [];
  const checkpoints: string[] = [];
  const observed = new Set([META, RESTORE, '/api/v1/me/bootstrap', `/api/v1/threads/${ACME.mainThread}/opening`, DRAFT]);
  let documents = 0, pageErrors = 0;
  const entry = (request: Request) => {
    const url = new URL(request.url());
    return { method: request.method(), path: url.pathname, query: url.search };
  };
  page.on('request', (request) => {
    const value = entry(request);
    if (request.isNavigationRequest() && request.frame() === page.mainFrame()) documents += 1;
    if (observed.has(value.path)) paths.push({ event: 'request', ...value });
    if (value.path === META) metaRequests.push(request);
    if (value.path === BOOTSTRAP) bootstrapRequests.push(request);
    if (value.path === RESTORE) restoreRequests.push(request);
  });
  page.on('response', (response) => {
    const value = entry(response.request());
    if (observed.has(value.path)) paths.push({ event: 'response', ...value, status: response.status() });
    if (value.path === BOOTSTRAP) bootstrapStatuses.push(response.status());
    if (value.path === RESTORE) restoreStatuses.push(response.status());
  });
  page.on('requestfailed', (request) => { if (entry(request).path === RESTORE) failedRestore.push(request); });
  page.on('pageerror', () => { pageErrors += 1; });
  await holdRequests(HOLD_RESTORE, HOLD_BOOTSTRAP);
  const waiting = async (hold: string) => (await heldRequests())[hold];

  // The browser's resource timing records full delivery of the opening's streamed body, the bootstrap line included.
  const completedRestore = () => page.evaluate((url) =>
    performance.getEntriesByName(url, 'resource').filter((entry) =>
      entry instanceof PerformanceResourceTiming && entry.responseEnd > 0 && entry.decodedBodySize > 0).length,
  restoreRequests[0]?.url() ?? '');
  const bootstrapReads = () => restoreRequests.flatMap((request) => readsOfOpening(request)).filter((read) => read === '/me/bootstrap');

  try {
    // A new document restores the real sign-in cookie; no cached JS client or injected auth state.
    await page.goto(address, { waitUntil: 'domcontentloaded' });
    await expect.poll(() => waiting(HOLD_RESTORE)).toBe(1);
    expect(await waiting(HOLD_BOOTSTRAP)).toBe(0);
    expect(bootstrapRequests).toEqual([]); expect(metaRequests).toEqual([]);
    const language = page.getByRole('radiogroup', { name: 'Language', exact: true });
    const appearance = page.getByRole('radiogroup', { name: 'Theme', exact: true });
    // A returning device draws the shell it kept, without its private names, while its cookie is restored (e01009e5d6,
    // a8ae461aa3, 1fef1fefd1): the sign-in frame is not shown to it, and nothing protected is painted.
    // The inlined start-up draws the kept shell and the application takes it over: both are the same inert picture.
    await expect(page.locator('[data-kept-shell]').first()).toBeVisible();
    await expect(language).toHaveCount(0);
    await expect(appearance).toHaveCount(0);
    await expect(main).toHaveCount(0);
    expect(bootstrapStatuses).toEqual([]);
    expect(restoreStatuses).toEqual([]);
    checkpoints.push('Kept shell drawn; real cookie restoration held; no independent Meta or premature bootstrap');

    await releaseRequests(HOLD_RESTORE);
    await expect.poll(() => restoreStatuses).toEqual([200]);
    await expect.poll(() => waiting(HOLD_BOOTSTRAP)).toBe(1);
    // Restoration establishes the reader. Its admitted aggregate still owns all
    // metadata/authority; protected content cannot paint while that reply is held.
    await expect(language).toHaveCount(0);
    await expect(appearance).toHaveCount(0);
    // The addressed thread's own opening needs no bootstrap to be drawn: its content is admitted before the frame's chrome.
    expect(bootstrapStatuses).toEqual([]);
    expect(bootstrapReads()).toHaveLength(1); expect(bootstrapRequests).toEqual([]); expect(metaRequests).toEqual([]);
    expect(failedRestore).toEqual([]);
    checkpoints.push('AuthFrame removed; one current bootstrap held; no protected thread body');

    await releaseRequests(HOLD_BOOTSTRAP);
    await expect(composer).toBeVisible();
    await expect(composer).toHaveValue(draft);
    await expect(page).toHaveURL(address);
    await expect.poll(completedRestore).toBe(1);
    expect(bootstrapStatuses).toEqual([]);
    expect(metaRequests).toEqual([]);
    expect(bootstrapRequests).toEqual([]);
    expect(bootstrapReads()).toHaveLength(1);
    expect(restoreRequests.map((request) => ({ ...entry(request), reads: readsOfOpening(request).map((read) => read.split('?')[0]) }))).toEqual([
      { method: 'POST', path: RESTORE, query: expect.stringMatching(/^\?read=/), reads: expect.arrayContaining(['/me/bootstrap', `/threads/${ACME.mainThread}/opening`]) }]);
    checkpoints.push('Addressed thread and saved draft ready; one authenticated bootstrap supplied current Meta and authority');

    const active = page.getByRole('tablist', { name: 'Main area', exact: true }).getByRole('tab', { selected: true });
    const tabId = await active.getAttribute('id');
    if (tabId === null) throw new Error('The addressed thread tab must have a stable identity');
    await page.locator('[data-navigation-rail]').getByRole('link', { name: 'Help', exact: true }).click();
    await expect(page).toHaveURL(new URL('/help', address).href);
    await expect(main.getByRole('searchbox', { name: 'Search the help', exact: true })).toBeVisible();
    await page.locator(`[id="${tabId}"]`).click();
    await expect(page).toHaveURL(address);
    await expect(composer).toHaveValue(draft);
    const away = await page.context().newPage();
    try { await away.bringToFront(); await page.bringToFront(); } finally { await away.close(); }
    await composer.focus();
    await expect(composer).toBeFocused();
    await expect(main.locator('[data-screen="thread"]')).toBeVisible();
    await expect(main.locator('[data-screen-loading]:visible')).toHaveCount(0);
    await expect(page.getByText('This view stopped responding. Reload it to continue.', { exact: true })).toHaveCount(0);
    await expect(page.getByText('This screen could not be shown', { exact: true })).toHaveCount(0);
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    await page.mouse.move(0, 0);
    await page.evaluate(() => document.fonts.ready);
    const screenshot = info.outputPath(`meta-admission-settled-${theme}.png`);
    await page.screenshot({ path: screenshot, fullPage: true, animations: 'disabled' });
    await info.attach(`meta-admission-settled-${theme}`, { path: screenshot, contentType: 'image/png' });
    expect(metaRequests.length).toBe(0);
    expect(bootstrapRequests.length).toBe(0);
    expect(bootstrapReads()).toHaveLength(1);
    expect(await completedRestore()).toBe(1);
    expect(failedRestore.length).toBe(0);
    expect(restoreRequests.length).toBe(1);
    expect(documents).toBe(1);
    expect(pageErrors).toBe(0);
    await expect(page).toHaveURL(address);
    await expect(composer).toHaveValue(draft);
    checkpoints.push('Help navigation, retained-tab return and browser focus stayed quiet; URL and draft retained');
  } finally {
    await releaseRequests();
    await page.unrouteAll({ behavior: 'wait' });
    await info.attach('meta-admission-paths.json', { contentType: 'application/json', body: JSON.stringify({ checkpoints, paths }, null, 2) });
  }
});
