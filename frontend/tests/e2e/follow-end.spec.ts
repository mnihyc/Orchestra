/** The round button that goes to the end: a row of its own under the conversation, a count only of rows that came below. */
import { expect, type Page, test } from '@playwright/test';

import { ago, area, conversation, MAIN, open, shoot, startIdle } from './polish-support.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { agentMessage, threadInput, turn, userMessage } from '../doubles/thread-rows.ts';
import { emit, playScene } from './support.ts';

startIdle();

const follow = (page: Page) => page.locator('[data-follow-button]');

test('the round button that goes to the end stands under the conversation and covers none of it, says nothing new when nothing is, counts the rows that came below, and goes away at the end', async ({ page }) => {
  await playScene(MAIN, 'long', 60);
  await open(page);
  await expect(follow(page)).toHaveCount(0);
  const owner = area(page);
  await owner.evaluate((element) => { element.scrollTop = Math.floor(element.scrollHeight / 2); });
  await expect(follow(page)).toBeVisible();
  // Nothing came after the reader left the end: no count.
  await expect(page.locator('[data-follow-row]')).not.toContainText(/\d/u);
  const box = await follow(page).boundingBox();
  const frame = await owner.boundingBox();
  expect(box).not.toBeNull(); expect(frame).not.toBeNull();
  // It has a row of its own below the scrolling area, at its right.
  expect(box!.y).toBeGreaterThanOrEqual(frame!.y + frame!.height - 1);
  expect(box!.x + box!.width / 2).toBeGreaterThan(frame!.x + frame!.width / 2);
  await shoot(page, 'follow-away');

  const began = ago(1_000);
  await emit(MAIN, {
    items: [userMessage('n-u1', 'One more question', { author: ADA, turn: 'n-t1', inputId: 'n-in1', at: began }), agentMessage('n-a1', 'One more answer', { turn: 'n-t1', phase: 'final', at: began })],
    turns: [turn('n-t1', { ordinal: 99, state: 'completed', inputId: 'n-in1', startedAt: began, completedAt: began })],
    inputs: [{ ...threadInput('n-in1', 'One more question', { author: ADA, position: '99', state: 'delivered' }), turn_id: 'n-t1', delivered_at: began }],
  });
  await expect(page.locator('[data-follow-row]')).toContainText(/^[1-9]\d*$/u);
  await shoot(page, 'follow-count');
  await follow(page).click();
  await expect(follow(page)).toHaveCount(0);
  await expect(conversation(page).getByText('One more answer')).toBeVisible();
});
