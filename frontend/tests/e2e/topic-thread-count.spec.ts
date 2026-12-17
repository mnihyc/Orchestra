/** The number beside a topic's Threads tab is the topic's own: it is there with the page, and follows a thread that came, moved away, was archived or deleted. */
import { expect, test, type Locator } from '@playwright/test';
import { ACME, changeTree, scenario, signIn } from './support';

const NEW_THREAD = '00000000-0000-4000-8003-0000000000aa';
const count = async (tab: Locator): Promise<number> => Number(/\d+/u.exec(await tab.innerText())?.[0] ?? Number.NaN);

test('the number of a topic\'s threads follows what comes, moves, is archived and is deleted', async ({ page }) => {
  await scenario(); await signIn(page);
  await page.goto(`/topic/${ACME.fixLogin}`);
  const tab = page.locator('[data-navigation-strip="tabs"] [data-tab-value="threads"]').first();
  await expect(tab).toContainText(/\d/u);
  const held = await count(tab);
  expect(held).toBeGreaterThan(1);

  // A thread made by somebody else.
  await changeTree([{ id: NEW_THREAD, kind: 'thread', name: 'Made while the page is open', parent_id: ACME.fixLogin }]);
  await expect.poll(() => count(tab)).toBe(held + 1);

  // Archived: still the topic's thread.
  await changeTree([{ id: NEW_THREAD, archived: true }]);
  await page.waitForTimeout(1_000);
  expect(await count(tab)).toBe(held + 1);

  // Moved to another topic.
  await changeTree([{ id: NEW_THREAD, parent_id: ACME.migrateCi }]);
  await expect.poll(() => count(tab)).toBe(held);

  // Moved back, then deleted.
  await changeTree([{ id: NEW_THREAD, parent_id: ACME.fixLogin, archived: false }]);
  await expect.poll(() => count(tab)).toBe(held + 1);
  await changeTree([{ id: NEW_THREAD, deleted: true }]);
  await expect.poll(() => count(tab)).toBe(held);
});
