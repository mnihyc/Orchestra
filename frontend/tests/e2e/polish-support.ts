/** What the browser cases about a working thread share: the thread they open, the pictures a run can be asked for, and how long ago a time was. */
import { type Locator, type Page, test } from '@playwright/test';

import { ACME, emit, PEOPLE, scenario, signIn } from './support.ts';

export const MAIN = ACME.mainThread;
const SHOTS = process.env.POLISH_SHOTS;

/** Every case starts with the main thread idle and empty. */
export function startIdle(): void {
  test.beforeEach(async () => {
    await scenario();
    await emit(MAIN, { thread: { state: 'idle' } });
  });
}

export const conversation = (page: Page) => page.getByRole('log', { name: 'Conversation' });
export const area = (page: Page): Locator => conversation(page).locator('xpath=ancestor::*[@data-scroll-area][1]');
export const head = (page: Page) => page.locator('[data-thread-header]');

export async function open(page: Page): Promise<void> {
  await signIn(page, PEOPLE.ada);
  await page.goto(`/thread/${MAIN}`);
}

export const ago = (ms: number) => new Date(Date.now() - ms).toISOString();

/** Looks at the page at the two widths, light and dark, when the run was asked for pictures (POLISH_SHOTS names the folder). */
export async function shoot(page: Page, name: string): Promise<void> {
  if (SHOTS === undefined) return;
  const held = page.viewportSize();
  for (const [width, height, scheme] of [[1440, 900, 'light'], [1440, 900, 'dark'], [400, 860, 'light'], [400, 860, 'dark']] as const) {
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ colorScheme: scheme });
    await page.waitForTimeout(1_200);
    await page.screenshot({ path: `${SHOTS}/${name}-${width}-${scheme}.png` });
  }
  await page.emulateMedia({ colorScheme: 'light' });
  if (held !== null) await page.setViewportSize(held);
  await page.waitForTimeout(500);
}
