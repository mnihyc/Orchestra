/** Work that goes on in the background is one piece on the screen: the thread says it still works, and the turns its finishing woke belong to the run. */
import { expect, test } from '@playwright/test';
import english from '../../src/i18n/en.json' with { type: 'json' };
import { prepareLayoutRoute, resourceFixtures, signInScreenRoute } from '../../e2e/layout-fixtures.ts';
import { ACME, scenario } from './support.ts';

const words = english;
const room = (fixture: 'background-running' | 'background-run-woken' | 'background-command') => ({ pattern: '/thread/$threadId', url: `/thread/${ACME.mainThread}`, fixture }) as const;

for (const width of [1440, 400] as const) for (const theme of ['light', 'dark'] as const) {
  test(`a thread that works in the background says so, and its woken turns are one run ${width}/${theme}`, async ({ page }, info) => {
    await scenario(); await resourceFixtures(page); await signInScreenRoute(page, { width, theme, locale: 'en' });

    // The turn ended with work still running: the head, the line of the dock and the notice are about work that goes on.
    const working = room('background-running');
    await prepareLayoutRoute(page, working); await page.goto(working.url);
    const header = page.locator('[data-thread-header]');
    await expect(header.getByRole('img', { name: words.thread.header.workingInBackground })).toBeVisible();
    await expect(header.getByText(words.state.idle, { exact: true })).toHaveCount(0);
    const line = page.locator('[data-status-line]').first();
    await expect(line).toContainText(words.thread.now.subagents_one.replace('{{count}}', '1'));
    await expect(line).toContainText(words.thread.now.commands_one.replace('{{count}}', '1'));
    await expect(page.getByText(words.thread.header.continuesInBackground, { exact: true })).toBeVisible();
    for (const old of [words.backgroundWake.willWake, words.backgroundWake.deferred, words.backgroundWake.overlapBilling]) await expect(page.getByText(old, { exact: true })).toHaveCount(0);
    // The left bar's row and the thread's tab carry the same working mark as the head, and no end card closes a run that still works.
    const mark = (scope: ReturnType<typeof page.locator>) => scope.getByRole('img', { name: words.thread.header.workingInBackground });
    // (At phone width the tree is a sheet that is not open.)
    if (width === 1440) await expect(mark(page.getByRole('treeitem').filter({ hasText: 'Main thread' }).first())).toBeVisible();
    await expect(mark(page.getByRole('tab', { name: /Main thread/ }).first())).toBeVisible();
    await expect(page.locator('[data-footer]')).toHaveCount(0);
    await expect(page.getByRole('textbox').first()).toBeEnabled();
    await page.screenshot({ path: info.outputPath(`working-${width}-${theme}.png`), animations: 'disabled' });

    // A command alone may never end (a dev server): the thread is at rest, its row and tab say so, the line is quiet and the end card stands.
    const only = room('background-command');
    await prepareLayoutRoute(page, only); await page.goto(only.url);
    await expect(header.getByText(words.state.idle, { exact: true })).toBeVisible();
    await expect(header.getByRole('img', { name: words.thread.header.workingInBackground })).toHaveCount(0);
    await expect(page.locator('[data-status-line]').first()).toContainText(words.thread.now.commands_one.replace('{{count}}', '1'));
    await expect(page.locator('[data-status-line] .animate-spin')).toHaveCount(0);
    await expect(page.getByRole('tab', { name: /Main thread/ }).first().getByRole('img', { name: words.thread.header.workingInBackground })).toHaveCount(0);
    if (width === 1440) await expect(page.getByRole('treeitem').filter({ hasText: 'Main thread' }).first().getByRole('img', { name: words.thread.header.workingInBackground })).toHaveCount(0);
    await expect(page.locator('[data-footer]')).toHaveCount(1);
    if (theme === 'light') await page.screenshot({ path: info.outputPath(`command-only-${width}-light.png`), animations: 'disabled' });

    // The turns the finish of that work woke are one piece: one line of work, one end card, each wake a step.
    const done = room('background-run-woken');
    await prepareLayoutRoute(page, done); await page.goto(done.url);
    await expect(page.getByText('All three modules are written; 16 tests pass.')).toBeVisible();
    await expect(page.locator('[data-work]')).toHaveCount(1);
    await expect(page.locator('[data-footer]')).toHaveCount(1);
    await expect(page.locator('[data-turn-files]')).toContainText(words.thread.turnFiles.reported_other.replace('{{count}}', '2'));
    await expect(header.getByText(words.state.idle, { exact: true })).toBeVisible();
    // The run reads as a turn does: the line holds the sentences said between the turns, the last answer stands below it.
    await expect(page.getByText('Both sub-agents are working; I will pick this up when they finish.')).toHaveCount(0);
    await page.screenshot({ path: info.outputPath(`run-folded-${width}-${theme}.png`), animations: 'disabled' });
    await page.locator('[data-work] [aria-expanded]').first().click();
    await expect(page.locator('[data-work]').getByText('Both sub-agents are working; I will pick this up when they finish.')).toBeVisible();
    await expect(page.getByText('Woken: Build slugify finished', { exact: true })).toBeVisible();
    await expect(page.getByText('Woken: Build wordcount finished', { exact: true })).toBeVisible();
    await page.screenshot({ path: info.outputPath(`run-open-${width}-${theme}.png`), animations: 'disabled' });

    // Review on the run's end card shows the run in the Changes section: never a second one for the thread.
    await page.locator('[data-turn-files]').getByRole('button', { name: words.thread.turnFiles.review, exact: true }).click();
    await expect(page.getByTestId('changes-panel')).toHaveCount(1);
    await expect(page.getByTestId('change-row')).toHaveCount(2);
    await page.screenshot({ path: info.outputPath(`review-${width}-${theme}.png`), animations: 'disabled' });
  });
}
