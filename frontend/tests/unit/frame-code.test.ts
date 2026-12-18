/** The frame's code is found by the build's plan: its exports by the names the build gave them, and the module itself where there is no plan. */
import { afterEach, expect, it } from 'vitest';

import { startupPlan } from '@/api/htmlReads';
import { frameFrom, loadFrameCode } from '@/shell/frameCode';

afterEach(() => { delete (window as Window & { __orchStartupPlan?: unknown }).__orchStartupPlan; });

it('hands on what the plan names, by the name the application uses', () => {
  const shell = () => null, reads = () => () => undefined;
  const frame = frameFrom({ r: shell, n: reads, other: 1 }, { Shell: 'r', startAddressedPageReads: 'n' });
  expect(frame.Shell).toBe(shell);
  expect(frame.startAddressedPageReads).toBe(reads);
});

it('keeps the plan beside the document\'s reads, so that a page that signed in finds the frame the same way', () => {
  expect(startupPlan()).toBeUndefined();
  (window as Window & { __orchStartupPlan?: unknown }).__orchStartupPlan = { frame: { file: 'assets/frame.js', initializers: ['i'], exports: { Shell: 'r' } } };
  expect(startupPlan()?.frame?.file).toBe('assets/frame.js');
});

it('takes the module itself where the document has no plan', async () => {
  const frame = await loadFrameCode();
  expect(frame.Shell).toBeDefined();
  expect(frame.startAddressedPageReads).toBeTypeOf('function');
}, 60_000);
