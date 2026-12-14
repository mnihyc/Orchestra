/** Status values retain their source, absent prices and idle states instead of fabricating zeros. */
import { expect, it } from 'vitest';
import { STATUS_ITEMS, outputSpeed } from '@/features/status-items/registry';
import { defaultStatus, moveStatus, readStatus, showStatus, stepStatus } from '@/features/status-items/arrangement';
import { loadWorkspace, saveWorkspace } from '@/features/workbench/persistence';
import { shippedLayout } from '@/features/workbench/Arrangements';
import { useWorkbench } from '@/features/workbench/store';
import { statusContext } from './status-items-fixtures';
import { planProvider } from './provider-plan-fixtures';

it('prefers reported output counts and explicitly marks the streamed estimate', () => {
  const context = statusContext();
  expect(outputSpeed(context)).toEqual({ speed: 48, estimated: false });
  const estimated = { ...context, turn: context.turn === null ? null : { ...context.turn, usage: null }, outputCounts: { ascii: 482, other: 0 } };
  expect(outputSpeed(estimated)).toEqual({ speed: 10, estimated: true });
  expect(STATUS_ITEMS.find((item) => item.id === 'speed')?.read(estimated)?.text).toBe('≈10 tok/s');
  expect(STATUS_ITEMS.find((item) => item.id === 'usage')?.read(estimated)?.text).toBe('Usage');
  expect(STATUS_ITEMS.find((item) => item.id === 'usage')?.read(estimated)?.details).toEqual([{ name: 'Input', value: '—' }, { name: 'Cached input', value: '—' }, { name: 'Output', value: '≈100' }]);
  expect(STATUS_ITEMS.find((item) => item.id === 'usage')?.read(context)?.details).toEqual([{ name: 'Input', value: '100' }, { name: 'Cached input', value: '0' }, { name: 'Output', value: '480' }]);
  const missing = { ...estimated, tokenEstimate: null };
  expect(outputSpeed(missing)).toBeNull();
  expect(STATUS_ITEMS.find((item) => item.id === 'usage')?.read(missing)).toBeNull();
  const different = { ...estimated, tokenEstimate: { ascii_prose_x100: 241, other_x100: 132 } };
  expect(outputSpeed(different)).toEqual({ speed: 20, estimated: true });
});

it('omits idle turn measurements and unknown cost, and preserves a priced estimate', () => {
  const context = statusContext(), idle = { ...context, thread: { ...context.thread, state: 'idle' as const } };
  for (const id of ['speed', 'elapsed', 'usage', 'turn_cost']) expect(STATUS_ITEMS.find((item) => item.id === id)?.read(idle)).toBeNull();
  expect(STATUS_ITEMS.find((item) => item.id === 'thread_cost')?.read(context)).toBeNull();
  context.thread.costs = { total: { credits: '1.25', estimated_credits: '0.25', unrated_tokens: 0 }, turn: null };
  expect(STATUS_ITEMS.find((item) => item.id === 'thread_cost')?.read(context)?.text).toBe('Thread ≈1.25 credits');
  context.thread.costs.total.credits = null;
  expect(STATUS_ITEMS.find((item) => item.id === 'thread_cost')?.read(context)).toBeNull();
});

it('keeps a paused turn’s usage breakdown and the wait of its oldest request on the one clock while omitting its speed', () => {
  const context = statusContext();
  if (context.turn === null) throw new Error('The current turn is required');
  context.thread.state = 'waiting_approval';
  context.turn.waiting_since = '2026-10-25T00:00:07Z';
  context.now = Date.parse('2026-10-25T00:10:07Z');
  expect(STATUS_ITEMS.find((item) => item.id === 'speed')?.read(context)).toBeNull();
  // The clock counts how long the oldest waiting request has waited (ten minutes), not the working time the wait froze.
  expect(STATUS_ITEMS.find((item) => item.id === 'elapsed')?.read(context)?.text).toBe('10m');
  expect(STATUS_ITEMS.find((item) => item.id === 'usage')?.read(context)?.text).toBe('Usage');
});

it('shows by default what is being done and the one clock on the live line, and keeps speed and usage details available to add', () => {
  const live = defaultStatus().filter((entry) => entry.place === 'live');
  expect(live.filter((entry) => entry.shown).map((entry) => entry.id)).toEqual(['phase', 'elapsed']);
  expect(live.filter((entry) => !entry.shown).map((entry) => entry.id)).toEqual(['speed', 'usage']);
  // Adding them again shows them, where they were.
  expect(showStatus(defaultStatus(), 'speed', 'live', true).find((entry) => entry.id === 'speed')).toEqual({ id: 'speed', place: 'live', shown: true });
});

it('keeps the status arrangement in the same per-person workspace across a reload', () => {
  const layout = shippedLayout('thread');
  const entries = stepStatus(showStatus(moveStatus(defaultStatus(), 'speed', 'bar'), 'usage', 'live', false), 'provider_window', -1);
  saveWorkspace('status-person', { arrangement: 'default', layout, focusedGroup: null, focusedTab: null, focusedMainGroup: null, focusedMainTab: null, activeContent: null, focusMode: false, closedTabs: [], statusItems: entries });
  expect(loadWorkspace('status-person').kept?.statusItems).toEqual(entries);
  expect(loadWorkspace('another-person').kept).toBeNull();
  expect(readStatus([{ id: 'speed', place: 'somewhere', shown: true }])).toEqual(defaultStatus());
});

it('resets the saved status arrangement with the existing Layout reset', () => {
  useWorkbench.getState().enter('status-reset-person', 'thread');
  useWorkbench.getState().setStatusItems(moveStatus(defaultStatus(), 'speed', 'header'));
  useWorkbench.getState().reset();
  expect(useWorkbench.getState().statusItems).toEqual(defaultStatus());
  expect(loadWorkspace('status-reset-person').kept?.statusItems).toEqual(defaultStatus());
  useWorkbench.getState().leave();
});

it('says how full the context is as a share of its window, and as the tokens alone where no window was reported', () => {
  const context = statusContext(), read = (usage: { context_used: number | null; context_window: number | null }) => STATUS_ITEMS.find((item) => item.id === 'context')?.read({ ...context, turn: null, thread: { ...context.thread, usage: { ...context.thread.usage!, ...usage } } });
  expect(read({ context_used: 152_000, context_window: 400_000 })?.text).toBe('Context 38%');
  expect(read({ context_used: 152_000, context_window: null })?.text).toBe('Context 152k');
  expect(read({ context_used: null, context_window: 400_000 })).toBeNull();
});

it('marks the usage chip with the program\'s standing warning and says it in the chip\'s tooltip', () => {
  const provider = planProvider();
  const read = (usageReport?: 'warning' | 'rejected' | null) => STATUS_ITEMS.find((item) => item.id === 'provider_window')?.read({ ...statusContext(), provider, ...(usageReport === undefined ? {} : { usageReport }) });
  expect(read()).toMatchObject({ warning: false });
  expect(read()?.hint).toBeUndefined();
  expect(read(null)?.hint).toBeUndefined();
  expect(read('warning')).toMatchObject({ warning: true, hint: expect.stringContaining('near its limit') as string });
  expect(read('rejected')).toMatchObject({ warning: true, hint: expect.stringContaining('at its limit') as string });
});
