/** A first visit asks for all the code its first screen needs with its first wave, not after the session has answered. Over a long line
 * every file asked after that answer is one more round trip before the screen (200 ms line, build 513: the frame's left bar and
 * services, what the page itself mounts, 0.6 s after the answer on every page). The built application is served by an HTTP/1.1 edge
 * that holds each answer for the round trip, and the session read is held a second longer, so that a request that waits for the
 * answer is asked well after it, and one that does not is asked before it. What is asked after the content is shown (a dialog's code
 * fetched while the page is idle) is no part of what the screen waits for. */
import { expect, test, type Page } from '@playwright/test';

import { asAdmin } from './admin-mode-support.ts';
import { ACME, scenario, signIn } from './support.ts';
import { slowEdge } from './slow-edge.ts';

const ROUND_TRIP_MS = 200;
const SESSION_HOLD_MS = 1_200;

const PAGES = [
  { name: 'a thread', address: `/thread/${ACME.mainThread}` },
  { name: 'a topic', address: `/topic/${ACME.fixLogin}` },
  { name: 'Providers', address: '/resources/providers' },
  { name: 'Management', address: '/admin/overview' },
];

test.beforeEach(async () => { await scenario(); });

interface Timed { path: string; asked: number; end: number }

/** Every script, style and word list the document fetched, and the session read, by the browser's own clock. */
async function fetched(page: Page): Promise<{ session: Timed; content: number; files: Timed[] }> {
  return await page.evaluate(() => {
    const entries = (performance.getEntriesByType('resource') as PerformanceResourceTiming[]).map((entry) => ({ path: new URL(entry.name).pathname,
      asked: Math.round(entry.startTime), end: Math.round(entry.responseEnd) }));
    const session = entries.find((entry) => entry.path === '/api/v1/auth/session/open');
    if (session === undefined) throw new Error('The document must have asked for its session.');
    const content = performance.getEntriesByName('orch/page/content', 'mark').at(-1)?.startTime ?? Infinity;
    return { session, content: Math.round(content), files: entries.filter((entry) => /^\/assets\/.+\.(?:js|css|mjs|json)$/.test(entry.path)) };
  });
}

for (const { name, address } of PAGES) {
  test(`${name} asks for no script, style or words once the session has answered and before its content is shown, on a first visit at 200 ms`, async ({ page, baseURL }) => {
    if (baseURL === undefined) throw new Error('The long-line case requires the owned fake-API test server.');
    await page.setViewportSize({ width: 1440, height: 900 });
    await signIn(page);
    if (address.startsWith('/admin')) { await page.goto('/admin/overview'); await asAdmin(page, true); }
    const edge = await slowEdge(baseURL, ROUND_TRIP_MS, { '/api/v1/auth/session/open': SESSION_HOLD_MS });
    try {
      // Another origin: no file, no kept list of reads and no worker of the earlier visits (a new browser); the session cookie is the person's.
      await page.goto(`${edge.origin}${address}`);
      await expect(page.locator(`[data-page-content][data-page-address^="${address}"]`)).toBeVisible();
      const { session, content, files } = await fetched(page);
      const late = files.filter((file) => file.asked >= session.end);
      process.stdout.write(`${name}: session answered at ${session.end} ms, content at ${content} ms; ${files.length} files, ${late.length} asked after the answer: ${JSON.stringify(late.map((file) => `${file.asked - session.end} ${file.path}`))}\n`);
      expect(late.filter((file) => file.asked < content).map((file) => file.path)).toEqual([]);
    } finally { await edge.close(); }
  });
}

