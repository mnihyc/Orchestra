/** What a working day in a thread needs of its screen: a turn's menu that stays whole in the window. */
import { expect, test } from '@playwright/test';

import { ago, area, conversation, MAIN, open, shoot, startIdle } from './polish-support.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { approvalItem, harnessApproval, threadInput, turn, userMessage } from '../doubles/thread-rows.ts';
import { addApproval, emit, playScene } from './support.ts';

startIdle();

for (const width of [1440, 400]) test(`a turn's "…" menu opens upward where the window's bottom would cut it (${width}px)`, async ({ page }) => {
  await page.setViewportSize({ width, height: width === 400 ? 860 : 900 });
  await playScene(MAIN, 'long', 40);
  await open(page);
  await expect(conversation(page)).toBeVisible();
  // The newest answer stands low in the window, just above the composer.
  const answer = conversation(page).locator('[data-item]').filter({ hasText: 'Check 7 keeps state' }).last();
  await answer.scrollIntoViewIfNeeded();
  await answer.hover();
  const more = answer.getByRole('button', { name: 'More actions for this item' }).last();
  await more.click();
  const menu = page.getByRole('menu');
  await expect(menu).toBeVisible();
  const box = (await menu.boundingBox())!;
  const opener = (await more.boundingBox())!;
  const window = page.viewportSize()!;
  // Below the opener there is less room than the menu needs, and above it there is more: it opens above, whole.
  expect(box.y + box.height, 'the menu opens above its opener').toBeLessThanOrEqual(opener.y + 1);
  expect(await menu.evaluate((element) => element.scrollHeight <= element.clientHeight + 1), 'the menu shows all its acts without scrolling').toBe(true);
  expect(box.y, 'the menu stays inside the window at its top').toBeGreaterThanOrEqual(0);
  expect(box.y + box.height, 'the menu is not cut by the window’s bottom').toBeLessThanOrEqual(window.height + 1);
});

/** A turn that waits for the person's answer to a plan of `lines` lines. */
async function planWaits(lines: number) {
  const began = ago(60_000);
  const plan = ['# Plan: add a titlecase module', ...Array.from({ length: lines }, (_, line) => `${line + 1}. Step ${line + 1}: write the part and its test, then run the suite once.`)].join('\n\n');
  const approval = harnessApproval('ap-plan', { threadId: MAIN, itemId: 'i-plan', title: 'The agent proposes a plan', requester: ADA, request: { request_kind: 'plan', options: [], detail: { plan } } });
  await addApproval(approval);
  await emit(MAIN, {
    items: [userMessage('p-u', 'Plan how to add a fourth module. Do not write yet.', { author: ADA, turn: 'p-t', inputId: 'p-in', at: began }),
      { ...approvalItem('i-plan', 'ap-plan', { turn: 'p-t', at: began }), payload: { approval_id: 'ap-plan', approval } } as never],
    turns: [turn('p-t', { ordinal: 1, state: 'running', inputId: 'p-in', startedAt: began, phase: { kind: 'working', since: began } })],
    inputs: [{ ...threadInput('p-in', 'Plan how to add a fourth module. Do not write yet.', { author: ADA, position: '1', state: 'delivered' }), turn_id: 'p-t', delivered_at: began }],
    thread: { state: 'waiting_approval' },
  });
}

for (const [width, height] of [[1440, 900], [400, 860], [400, 700], [400, 600]] as const) for (const lines of [3, 40]) test(`a plan's two answers stand in view at the card's foot whatever its length (${lines} steps, ${width}x${height})`, async ({ page }) => {
  await page.setViewportSize({ width, height });
  await planWaits(lines);
  await open(page);
  const card = page.locator('[data-pinned-approvals]');
  await expect(card).toBeVisible();
  const proceed = card.getByRole('button', { name: 'Proceed' }), keep = card.getByRole('button', { name: 'Keep planning' });
  for (const button of [proceed, keep]) {
    await expect(button).toBeVisible();
    const box = (await button.boundingBox())!;
    expect(box.y + box.height, 'the answer is inside the window').toBeLessThanOrEqual(height);
    expect(box.y).toBeGreaterThanOrEqual(0);
  }
  const body = card.locator('[data-approval-body]');
  const scrolls = await body.evaluate((element) => element.scrollHeight > element.clientHeight + 1);
  // A long plan scrolls inside the card and shows that it goes on; a short one is whole and shows no fade.
  if (lines > 10) expect(scrolls).toBe(true);
  await expect(card.locator('[data-approval-fade]')).toHaveCount(scrolls ? 1 : 0);
  if (scrolls) {
    await body.evaluate((element) => { element.scrollTop = element.scrollHeight; });
    await expect(card.locator('[data-approval-fade]')).toHaveCount(0);
    await expect(proceed).toBeVisible();
  }
  await shoot(page, `plan-card-${lines}`);
});

test('no jump button shows while the sent message is held at the top and the reader has not moved', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await playScene(MAIN, 'long', 40);
  await open(page);
  await expect(conversation(page)).toBeVisible();
  await area(page).evaluate((port) => { port.scrollTop = port.scrollHeight; });
  await page.getByRole('textbox', { name: 'Message to the agent' }).fill('Count to sixty');
  await page.getByRole('textbox', { name: 'Message to the agent' }).press('Enter');
  await expect(page.locator('[data-sent-message]')).toBeVisible();
  await page.waitForTimeout(1_500);
  await expect(page.locator('[data-follow-button]')).toHaveCount(0);
  await shoot(page, 'held-no-jump');
});
