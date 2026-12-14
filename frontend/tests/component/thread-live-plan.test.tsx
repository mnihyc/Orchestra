/** The current plan ticks in place; its slim line follows actual pending work, completion and the native pointer. */
import { act, cleanup, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { afterEach, expect, it, vi } from 'vitest';
import { PlanLine } from '@/features/timeline/PlanLine';
import { Plan } from '@/features/timeline/items/Plan';
import type { Item, PlanStep } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { threadViewOf, threadWriter, useThreadPart } from '@/realtime/stores/thread';
import { plan, turn } from '../doubles/thread-rows';
import { snapshot } from '../unit/continuation-fixtures';
import { show } from './support';
vi.mock('@/features/timeline/ItemActions', () => ({ ItemFrame: ({ children }: { children: ReactNode }) => children }));
const THREAD = 'live-plan';
const jump = vi.fn();
function item(steps: PlanStep[], seq: number): Extract<Item, { kind: 'plan' }> {
  const row = plan('plan-one', steps, { turn: 'current-turn' });
  if (row.kind !== 'plan') throw new Error('The fixture is a native plan');
  return { ...row, thread_id: THREAD, seq_created: 5, seq_updated: seq };
}
function seed(row: Item, current = 'current-turn') {
  const native = snapshot(null);
  threadWriter.reset(THREAD, { ...native, thread: { ...native.thread, id: THREAD, state: 'running', current_turn_id: current }, items: [row],
    turns: [{ ...turn(current, { ordinal: 1, state: 'running', inputId: 'input' }), thread_id: THREAD, seq_updated: 5 }] }, false);
}
function Harness() {
  const row = useThreadPart(THREAD, (view) => view.items.get('plan-one'));
  return <>{row?.kind === 'plan' && <Plan item={row} />}<PlanLine threadId={THREAD} onJump={jump} /></>;
}
afterEach(async () => { cleanup(); threadWriter.evict(THREAD); jump.mockReset(); await setLocale('en'); });

it.each(['en', 'zh-CN'] as const)('keeps one native card and follows the actual pending step and completion in %s', async (locale) => {
  await setLocale(locale);
  seed(item([{ text: 'Review first', status: 'in_progress' }, { text: 'Already checked', status: 'completed' }], 10));
  const view = show(<Harness />);
  const card = view.container.querySelector('[data-plan="plan-one"]');
  const line = screen.getByRole('button', { name: `${i18n.t('timeline.planLine.step', { index: '1', total: '2' })}: Review first` });
  await userEvent.click(line); expect(jump).toHaveBeenCalledWith('plan-one');
  act(() => threadWriter.apply(THREAD, { items: [item([{ text: 'Review first', status: 'completed' }, { text: 'Already checked', status: 'completed' }], 11)] }));
  expect(view.container.querySelector('[data-plan="plan-one"]')).toBe(card);
  expect(screen.getByRole('button', { name: i18n.t('timeline.planLine.done', { count: 2, number: '2' }) })).toBeVisible();
  const first = within(screen.getByRole('region', { name: i18n.t('timeline.plan.title') })).getByText('Review first').closest('li');
  if (first === null) throw new Error('A plan step is a list row');
  expect(first.querySelector('.lucide-check')).toBeInTheDocument();
  expect(within(first).getByText(i18n.t('timeline.plan.status.completed'))).toBeInTheDocument();
  const native = threadViewOf(THREAD).thread;
  if (native === null) throw new Error('The plan retains its native thread');
  act(() => threadWriter.apply(THREAD, { thread: { ...native, seq: 20, current_turn_id: null, state: 'idle' } }));
  expect(screen.queryByRole('button', { name: i18n.t('timeline.planLine.done', { count: 2, number: '2' }) })).toBeNull();
  expect(view.container.querySelector('[data-plan="plan-one"]')).toBe(card);
});

it('says how many steps are in progress when several are, and how many are done when none is', () => {
  const steps: PlanStep[] = [{ text: 'Write A', status: 'in_progress' }, { text: 'Write B', status: 'in_progress' }, { text: 'Write C', status: 'in_progress' }, { text: 'Merge', status: 'pending' }, { text: 'Ship', status: 'completed' }];
  seed(item(steps, 10));
  show(<Harness />);
  expect(screen.getByRole('button', { name: '3 of 5 steps in progress' })).toBeVisible();
  act(() => threadWriter.apply(THREAD, { items: [item(steps.map((step) => step.status === 'in_progress' ? { ...step, status: 'completed' as const } : step), 11)] }));
  expect(screen.getByRole('button', { name: '4 of 5 steps done' })).toBeVisible();
  act(() => threadWriter.apply(THREAD, { items: [item(steps.map((step, at) => at === 2 ? { ...step, status: 'pending' as const } : { ...step, status: at === 4 ? 'completed' as const : 'pending' as const }), 12)] }));
  expect(screen.getByRole('button', { name: '1 of 5 steps done' })).toBeVisible();
});

it('does not revive a plan from an earlier turn while another turn runs', () => {
  seed(item([{ text: 'Old step', status: 'in_progress' }], 10), 'new-current-turn');
  show(<PlanLine threadId={THREAD} onJump={jump} />);
  expect(screen.queryByRole('button')).toBeNull();
});

it('counts and lists only the running turn’s tasks: new or changed ones and those still open, not those done in an earlier turn', () => {
  const native = snapshot(null);
  const earlier = { ...plan('plan-old', [{ text: 'Done long ago', status: 'completed' }, { text: 'Still to do', status: 'pending' }], { turn: 'old-turn' }), thread_id: THREAD, seq_created: 3, seq_updated: 3 };
  const now = { ...item([{ text: 'Done long ago', status: 'completed' }, { text: 'Still to do', status: 'completed' }, { text: 'New this turn', status: 'in_progress' }], 12), seq_created: 6 };
  threadWriter.reset(THREAD, { ...native, thread: { ...native.thread, id: THREAD, state: 'running', current_turn_id: 'current-turn' }, items: [earlier, { ...now }],
    turns: [{ ...turn('old-turn', { ordinal: 1, state: 'completed', inputId: 'in-old' }), thread_id: THREAD, seq_updated: 3 }, { ...turn('current-turn', { ordinal: 2, state: 'running', inputId: 'input' }), thread_id: THREAD, seq_updated: 5 }] }, false);
  show(<Harness />);
  const card = screen.getByRole('region', { name: i18n.t('timeline.plan.title') });
  expect(within(card).queryByText('Done long ago')).toBeNull();
  expect(within(card).getByText('New this turn')).toBeVisible();
  expect(within(card).getByText(i18n.t('timeline.plan.progress', { done: '1', total: '2' }))).toBeVisible();
  expect(screen.getByRole('button', { name: `${i18n.t('timeline.planLine.step', { index: '2', total: '2' })}: New this turn` })).toBeVisible();
});

it('draws up to eight tasks whole and opens the rest in place', async () => {
  const steps: PlanStep[] = Array.from({ length: 11 }, (_, at) => ({ text: `Task ${at + 1}`, status: 'pending' as const }));
  seed(item(steps, 10));
  show(<Harness />);
  const card = screen.getByRole('region', { name: i18n.t('timeline.plan.title') });
  expect(within(card).getAllByRole('listitem')).toHaveLength(8);
  await userEvent.click(within(card).getByRole('button', { name: i18n.t('timeline.plan.showAll', { count: 11 }) }));
  expect(within(card).getAllByRole('listitem')).toHaveLength(11);
});
