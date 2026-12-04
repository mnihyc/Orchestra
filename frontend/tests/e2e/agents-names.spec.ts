/** The agents list names each running sub-agent by its task, with its kind as the small second word. */
import { expect, test } from '@playwright/test';

import { ago, MAIN, open, shoot, startIdle } from './polish-support.ts';
import { ADA } from '../doubles/thread-scenes.ts';
import { threadInput, toolCall, turn, userMessage } from '../doubles/thread-rows.ts';
import { emit } from './support.ts';

startIdle();

for (const width of [1280, 400]) test(`the agents list names each running sub-agent by its task, with its kind as a small second word, one line each (${width}px)`, async ({ page }) => {
  await page.setViewportSize({ width, height: 860 });
  await open(page);
  const started = ago(187_000);
  const worker = (id: string, task: string, stream: string) => toolCall(id, { kind: 'subagent', child_stream: stream, name: task, role: 'general-purpose', prompt: task, state: 'running' },
    { title: task, status: 'in_progress', turn: 'c-t1', at: started });
  await emit(MAIN, {
    items: [userMessage('c-u1', 'Build two modules in parallel', { author: ADA, turn: 'c-t1', inputId: 'c-in1', at: started }),
      worker('w-1', 'Build slugify module', 'sub:one'), worker('w-2', 'Build wordcount module', 'sub:two')],
    turns: [turn('c-t1', { ordinal: 1, state: 'running', inputId: 'c-in1', startedAt: started, phase: { kind: 'working', since: started } })],
    inputs: [{ ...threadInput('c-in1', 'Build two modules in parallel', { author: ADA, position: '1', state: 'delivered' }), turn_id: 'c-t1', delivered_at: started }],
    thread: { state: 'running' },
  });
  // The button counts the agents that work now: the two sub-agents and the main agent, whose turn runs.
  await page.getByRole('button', { name: /^3 agents/u }).click();
  const panel = page.locator('[data-agents-panel]');
  await expect(panel).toBeVisible();
  for (const [id, task] of [['w-1', 'Build slugify module'], ['w-2', 'Build wordcount module']] as const) {
    const entry = panel.locator(`[data-agent="${id}"]`);
    const name = entry.locator('[data-overflow-text]');
    await expect(name).toHaveText(task);
    // The task is whole, and the kind follows it on the same line.
    expect(await name.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true);
    // The kind is drawn whole or not at all, never cut to a stump, and when it is drawn it follows the task on the same line.
    const kind = entry.locator('[data-agent-kind]');
    if (await kind.isVisible()) {
      expect(await kind.evaluate((element) => element.scrollWidth <= element.clientWidth)).toBe(true);
      const [named, kinded] = [await name.boundingBox(), await kind.boundingBox()];
      expect(kinded!.x).toBeGreaterThan(named!.x + named!.width - 1);
      expect(Math.abs(kinded!.y + kinded!.height / 2 - (named!.y + named!.height / 2))).toBeLessThan(named!.height);
    }
  }
  if (width === 1280) await shoot(page, 'agents-running');
});

for (const width of [1280, 400]) test(`two running sub-agents whose names begin alike are told apart by their ends, and the panel is at least 320px (${width}px)`, async ({ page }) => {
  await page.setViewportSize({ width, height: 860 });
  await open(page);
  const started = ago(95_000);
  const names = ['Build slugify in walk-demo3 and soak', 'Build wordcount in walk-demo3 and soak', 'Build slugify in walk-demo3 and test'];
  const worker = (id: string, task: string, stream: string) => toolCall(id, { kind: 'subagent', child_stream: stream, name: task, role: 'general-purpose', prompt: task, state: 'running' },
    { title: task, status: 'in_progress', turn: 'c-t1', at: started });
  await emit(MAIN, {
    items: [userMessage('c-u1', 'Build in parallel', { author: ADA, turn: 'c-t1', inputId: 'c-in1', at: started }), ...names.map((task, index) => worker(`w-${index}`, task, `sub:${index}`))],
    turns: [turn('c-t1', { ordinal: 1, state: 'running', inputId: 'c-in1', startedAt: started, phase: { kind: 'working', since: started } })],
    inputs: [{ ...threadInput('c-in1', 'Build in parallel', { author: ADA, position: '1', state: 'delivered' }), turn_id: 'c-t1', delivered_at: started }],
    thread: { state: 'running' },
  });
  await page.getByRole('button', { name: /^4 agents/u }).click();
  const panel = page.locator('[data-agents-panel]');
  await expect(panel).toBeVisible();
  expect((await panel.boundingBox())!.width).toBeGreaterThanOrEqual(319);
  const shown: string[] = [];
  for (const index of [0, 1, 2]) {
    const name = panel.locator(`[data-agent="w-${index}"] [data-overflow-text]`).first();
    const text = (await name.textContent()) ?? '';
    shown.push(text);
    // Whole where it fits, else cut in its middle with its beginning and its end; never more than its place.
    expect(await name.evaluate((element) => element.scrollWidth <= element.clientWidth + 1)).toBe(true);
    if (text !== names[index]) { expect(text).toContain('…'); expect(text.startsWith('Build ')).toBe(true); expect(text.endsWith(names[index]!.slice(-4))).toBe(true); }
  }
  expect(new Set(shown).size).toBe(3);
  await shoot(page, `agents-alike-${width}`);
});
