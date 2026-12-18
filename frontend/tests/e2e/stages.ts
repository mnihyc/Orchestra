/** Counting what an act waits for: its API requests, each with the stage it stood in (one more than the latest answer that had
 * come back when it was asked). Over a long line every stage is a round trip, whatever its size: the figure to hold down. */
import type { Page } from '@playwright/test';

export interface Exchange { path: string; asked: number; end: number; stage: number }

/** Requests as the browser timed them, in the page's own clock (milliseconds), with their stages. A request asked within `slack`
 * of an answer's end is taken as asked after it: one frame's work between an answer and the request that waits for it. */
export function staged(timed: readonly { path: string; asked: number; end: number }[], slack = 5): Exchange[] {
  const ordered = [...timed].sort((one, other) => one.asked - other.asked || one.end - other.end);
  const done: Exchange[] = [];
  for (const request of ordered) {
    const before = done.filter((other) => other.end <= request.asked + slack).map((other) => other.stage);
    done.push({ ...request, stage: 1 + Math.max(0, ...before) });
  }
  return done;
}

/** Records the moment the pointer first reaches something after this call, or the press itself (capture phase, so before anything that
 * answers it), for `afterPress` to read: what a link under the pointer fetches ahead of the press (its code) is part of the act. */
export async function recordPress(page: Page): Promise<void> {
  await page.evaluate(() => {
    const w = window as Window & { __pressAt?: number | null; __pressing?: boolean };
    w.__pressAt = null;
    if (w.__pressing) return;
    w.__pressing = true;
    for (const type of ['pointerover', 'pointerdown', 'click']) document.addEventListener(type, () => { w.__pressAt ??= performance.now(); }, true);
  });
}

/** The page's API requests since the recorded press, with their stages, and when the first content mark for an address matching
 * `shown` came (milliseconds after the press). */
export async function afterPress(page: Page, shown: RegExp, showIds = false): Promise<{ content: number; exchanges: Exchange[] }> {
  const handle = await page.waitForFunction(({ source, ids }) => {
    const w = window as Window & { __pressAt?: number | null };
    const at = w.__pressAt;
    if (at === null || at === undefined) return false;
    const pattern = new RegExp(source);
    const found = performance.getEntriesByName('orch/page/content', 'mark').find((entry) => entry.startTime >= at
      && pattern.test(((entry as PerformanceMark).detail as { address?: string } | null)?.address ?? ''));
    if (found === undefined) return false;
    const timed = (performance.getEntriesByType('resource') as PerformanceResourceTiming[])
      .filter((entry) => (new URL(entry.name).pathname.startsWith('/api/v1/') || new URL(entry.name).pathname.startsWith('/assets/')) && !new URL(entry.name).pathname.endsWith('/ws') && entry.startTime >= at)
      .map((entry) => ({ path: new URL(entry.name).pathname.replace('/api/v1', '').replace(/([0-9a-f]{8})-[0-9a-f-]{27}/g, (_, head: string) => `:${ids ? head : 'id'}`) + new URL(entry.name).search.slice(0, 50),
        asked: Math.round(entry.startTime - at), end: Math.round(entry.responseEnd - at) }));
    return { content: Math.round(found.startTime - at), timed };
  }, { source: shown.source, ids: showIds }, { polling: 50, timeout: 60_000 });
  const value = await handle.jsonValue() as { content: number; timed: { path: string; asked: number; end: number }[] };
  return { content: value.content, exchanges: staged(value.timed) };
}

/** Waits until the page has asked for nothing for `quietMs` (what it asks after its content mark belongs to the act too). Playwright's own `networkidle`
 * answers at once in a page that has been idle before, whatever it asks after. Call it once the answers the act waits for have come. */
export async function quiet(page: Page, quietMs = 800): Promise<void> {
  await page.waitForFunction((span) => {
    const w = window as Window & { __lastCount?: number; __lastChange?: number };
    const count = performance.getEntriesByType('resource').length, now = performance.now();
    if (w.__lastCount !== count || w.__lastChange === undefined) { w.__lastCount = count; w.__lastChange = now; return false; }
    return now - w.__lastChange >= span;
  }, quietMs, { polling: 100, timeout: 60_000 });
}

/** When the first mark of this name (`orch/tab/opened`, say) was made after the recorded press, in milliseconds after it; `null` where none was. */
export async function markedAfterPress(page: Page, name: string): Promise<number | null> {
  return page.evaluate((wanted) => {
    const at = (window as Window & { __pressAt?: number | null }).__pressAt;
    if (at === null || at === undefined) return null;
    const found = performance.getEntriesByName(wanted, 'mark').find((entry) => entry.startTime >= at);
    return found === undefined ? null : Math.round(found.startTime - at);
  }, name);
}
