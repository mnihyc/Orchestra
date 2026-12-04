/** A thread opened while its turn runs opens at the newest step and follows it. */
import { expect, type Page, test } from '@playwright/test';

import { ago, area, conversation, MAIN, open, shoot, startIdle } from './polish-support.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { command, threadInput, turn, userMessage } from '../doubles/thread-rows.ts';
import { emit, playScene } from './support.ts';

startIdle();

const follow = (page: Page) => page.locator('[data-follow-button]');

async function running(started: string, more: { waitingSince?: string; approval?: boolean } = {}): Promise<void> {
  await emit(MAIN, {
    items: [userMessage('c-u1', 'Build the module', { author: ADA, turn: 'c-t1', inputId: 'c-in1', at: started }), command('c-c1', { command: 'npm test', exit: null, turn: 'c-t1', status: 'in_progress', at: started })],
    turns: [turn('c-t1', { ordinal: 1, state: 'running', inputId: 'c-in1', startedAt: started, phase: { kind: 'working', since: started }, ...(more.waitingSince === undefined ? {} : { waitingSince: more.waitingSince }) })],
    inputs: [{ ...threadInput('c-in1', 'Build the module', { author: ADA, position: '1', state: 'delivered' }), turn_id: 'c-t1', delivered_at: started }],
    thread: { state: more.approval === true ? 'waiting_approval' : 'running' },
  });
}

test('a thread opened while its turn runs opens at the newest step and follows it, though its reader had left it higher up', async ({ page }) => {
  await playScene(MAIN, 'long', 60);
  await open(page);
  await expect(follow(page)).toHaveCount(0);
  await area(page).evaluate((element) => { element.scrollTop = 0; });
  await expect(follow(page)).toBeVisible();
  // The reader leaves it there; a turn then runs, and the page is opened again.
  await running(ago(30_000));
  await page.reload();
  await expect(conversation(page).getByText('npm test').first()).toBeVisible();
  await expect(follow(page)).toHaveCount(0);
  await emit(MAIN, { items: [command('c-c2', { command: 'npm run lint', exit: null, turn: 'c-t1', status: 'in_progress', at: ago(1_000) })] });
  await expect(conversation(page).getByText('npm run lint').first()).toBeInViewport();
  await shoot(page, 'reload-running');
});
