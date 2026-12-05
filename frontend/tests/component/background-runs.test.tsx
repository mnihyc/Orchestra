/** A run of work that went on in the background is one piece on the screen: one line of work, each wake a step, one end card, and a head that says it still works. */
import { useImperativeHandle } from 'react';
import { cleanup, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type * as Personal from '@/api/personal';
import type * as Live from '@/realtime/live';
import { client } from '@/api/client';
import { captureThreadRead } from '@/api/threadRead';
import { Timeline } from '@/features/timeline/Timeline';
import type { Item, MarkerPayload, Turn } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { useAppearance } from '@/lib/appearance';
import { formatSpan } from '@/lib/time';
import { threadWriter } from '@/realtime/stores/thread';
import type { VirtualListProps } from '@/ui/VirtualList';
import { me, userRef } from '../doubles/fixtures';
import { backgroundWake, backgroundWork } from '../doubles/background-wake';
import { executionDisplay } from '../doubles/thread-display';
import { usePublishBackgroundWorking } from '@/features/thread/backgroundWorking';
import { WorkingThreadStateIcon } from '@/features/thread/WorkingThreadStateIcon';
import { agentMessage, change, command, fileChange, marker, turn, userMessage } from '../doubles/thread-rows';
import { A, snapshot } from '../unit/continuation-fixtures';
import { show, skipOverflowFallback } from './support';

skipOverflowFallback();

const wire = vi.hoisted(() => { const state: Record<string, unknown> = {}; return { state }; });
vi.mock('@/api/personal', async (original) => ({ ...await original<typeof Personal>(),
  meStateQuery: { queryKey: ['me-state'], queryFn: () => Promise.resolve(wire.state), staleTime: Infinity },
  setMeState: (key: string, value: unknown) => { wire.state = { ...wire.state, [key]: value }; return Promise.resolve(); },
}));
vi.mock('@/realtime/live', async (original) => ({ ...await original<typeof Live>(), useSocketStatus: () => ({ phase: 'ready' }) }));
// Geometry belongs to the browser controls; render every planned row to inspect its actual content here.
vi.mock('@/ui/VirtualList', () => ({ VirtualList: (props: VirtualListProps) => {
  useImperativeHandle(props.ref, () => ({ scrollToEnd: () => undefined, scrollToKey: () => true, isAtEnd: () => true, element: () => null }));
  return <ol aria-label={props.label}>{Array.from({ length: props.count }, (_, index) => <li key={props.keyOf(index)}>{props.render(index)}</li>)}</ol>;
} }));
vi.mock('@/features/timeline/StatusLine', () => ({ StatusLine: () => null }));

const appearance = useAppearance.getState();
const themeBefore = document.documentElement.dataset.theme;
const session = client.session.getState();
const ids: string[] = [];
beforeEach(() => { wire.state = {}; client.session.setState({ status: 'signed_in', userId: 'turn-shape-reader', readerVersion: 1 }); });
afterEach(async () => {
  cleanup(); for (const id of ids.splice(0)) threadWriter.evict(id); client.session.setState(session); useAppearance.setState(appearance);
  if (themeBefore === undefined) delete document.documentElement.dataset.theme; else document.documentElement.dataset.theme = themeBefore;
  await setLocale('en');
});

const START = Date.parse('2026-12-04T06:00:00.000Z');
const at = (seconds: number): string => new Date(START + seconds * 1_000).toISOString();

function hold(items: Item[], turns: Turn[], more: { thread?: Record<string, unknown> } = {}): string {
  const source = snapshot(); const id = source.thread.id; ids.push(id);
  const numbered = items.map((item, index) => ({ ...item, thread_id: id, continuation_id: A, seq_created: index + 1, seq_updated: index + 1 }));
  threadWriter.reset(id, { ...source, thread: { ...source.thread, state: 'idle', current_turn_id: null, ...more.thread }, turns, items: numbered }, false, captureThreadRead(id));
  return id;
}

const ADA = userRef(me(1, 'ada', 'Ada Lovelace'));
const wake = (id: string, turnId: string, input: string, label: string): Item => marker(id, { marker: 'background_wake', data: { admitted: true, input_id: input,
  causes: [{ id: `${id}-c`, kind: 'subagent', label, state: 'completed', can_end: false, exit_code: null, name: null, nickname: null, native_item_ref: 'x', run_id: null, origin_turn: 'r1', role: null }] } } as unknown as MarkerPayload, { turn: turnId });

/** A message, a turn that ended with sub-agents still working, and the two turns their finishing woke. */
function woken() {
  const items = [
    userMessage('ask', 'Build both modules', { turn: 'r1', author: ADA }),
    command('c1', { command: 'node --test', output: 'ok', exit: 0, turn: 'r1' }),
    fileChange('f1', { turn: 'r1', changes: [change('src/slugify.js', '+one\n+two', { change: 'add' })] }),
    agentMessage('say1', 'The agents are working.', { turn: 'r1' }),
    wake('w2', 'r2', 'in2', 'Build slugify'),
    command('c2', { command: 'cat slugify.js', output: 'x', exit: 0, turn: 'r2' }),
    fileChange('f2', { turn: 'r2', changes: [change('src/wordcount.js', '+one\n+two\n+three', { change: 'add' })] }),
    agentMessage('say2', 'slugify is done.', { turn: 'r2' }),
    wake('w3', 'r3', 'in3', 'Build wordcount'),
    agentMessage('say3', 'Both modules are written.', { turn: 'r3' }),
  ];
  const turns = [
    turn('r1', { ordinal: 1, state: 'completed', inputId: 'in1', startedAt: at(0), completedAt: at(31), waitedMs: 0 }),
    turn('r2', { ordinal: 2, state: 'completed', inputId: 'in2', startedAt: at(100), completedAt: at(104) }),
    turn('r3', { ordinal: 3, state: 'completed', inputId: 'in3', startedAt: at(150), completedAt: at(155) }),
  ];
  return { items, turns };
}

it('draws the turns that background work woke as one line of work, each wake a step, and one end card', async () => {
  const { items, turns } = woken();
  const id = hold(items, turns);
  const view = show(<Timeline threadId={id} item={null} empty={null} />);
  expect(await screen.findByText('Build both modules')).toBeVisible();
  // One line for the whole run: from the first start to the last end, 2m 35s.
  const lines = view.container.querySelectorAll<HTMLElement>('[data-work]');
  expect(lines).toHaveLength(1);
  const line = view.container.querySelector<HTMLElement>('[data-fold="r1"]');
  if (line === null) throw new Error('the run has one line of work');
  expect(line).toHaveTextContent(i18n.t('timeline.group.workedFor', { time: formatSpan(155_000, { locale: 'en', timeZone: 'UTC' }) }));
  expect(line).toHaveTextContent(i18n.t('timeline.group.commands', { count: 2 }));
  // Only the last answer stands below the line; what was said at the end of the turns before is inside it.
  expect(screen.getByText('Both modules are written.')).toBeVisible();
  for (const text of ['The agents are working.', 'slugify is done.']) expect(screen.queryByText(text)).not.toBeInTheDocument();
  expect(view.container.querySelector('[data-fold="r2"]')).toBeNull();
  expect(view.container.querySelector('[data-fold="r3"]')).toBeNull();
  // One card ends the run, with every file of every turn.
  expect(view.container.querySelectorAll('[data-footer]')).toHaveLength(1);
  const card = view.container.querySelector<HTMLElement>('[data-turn-files]');
  expect(card).toHaveTextContent(i18n.t('thread.turnFiles.reported', { count: 2 }));
  expect(card).toHaveTextContent(i18n.t('thread.turnFiles.toolLines', { added: 5, removed: 0 }));
  // Each wake is one small step line inside the opened line.
  await userEvent.click(line);
  expect(screen.getByText('Woken: Build slugify finished')).toBeVisible();
  const order = [...view.container.querySelectorAll('[data-work] li')].map((entry) => entry.textContent);
  const at = (words: string) => order.findIndex((entry) => entry.includes(words));
  expect(at('The agents are working.')).toBeLessThan(at('Woken: Build slugify finished'));
  expect(at('Woken: Build slugify finished')).toBeLessThan(at('slugify is done.'));
  expect(at('slugify is done.')).toBeLessThan(at('Woken: Build wordcount finished'));
  expect(screen.getByText('Woken: Build wordcount finished')).toBeVisible();
  expect(view.container).not.toHaveTextContent('Woken by');
});

it('draws a run of one turn as a turn is drawn', async () => {
  const id = hold([userMessage('ask', 'Run it', { turn: 'solo', author: ADA }), command('run', { command: 'ls', output: '', exit: 0, turn: 'solo' }), agentMessage('answer', 'Done.', { turn: 'solo' })],
    [turn('solo', { ordinal: 1, state: 'completed', inputId: 'in', startedAt: at(0), completedAt: at(12) })]);
  const view = show(<Timeline threadId={id} item={null} empty={null} />);
  const line = await waitFor(() => { const found = view.container.querySelector<HTMLElement>('[data-fold="solo"]'); if (found === null) throw new Error('waiting'); return found; });
  expect(line).toHaveTextContent(i18n.t('timeline.group.workedFor', { time: formatSpan(12_000, { locale: 'en', timeZone: 'UTC' }) }));
  expect(view.container.querySelectorAll('[data-footer]')).toHaveLength(1);
});

it('says in Chinese that a wake woke the turn', async () => {
  await setLocale('zh-CN'); useAppearance.setState({ locale: 'zh-CN', timeZone: 'UTC' });
  const { items, turns } = woken();
  const id = hold(items, turns);
  const view = show(<Timeline threadId={id} item={null} empty={null} />);
  const line = await waitFor(() => { const found = view.container.querySelector<HTMLElement>('[data-fold="r1"]'); if (found === null) throw new Error('waiting'); return found; });
  if (line.getAttribute('aria-expanded') !== 'true') await userEvent.click(line);
  expect(view.container.querySelector('[data-background-wake]')).toHaveTextContent('已唤醒：Build slugify 已完成');
});

function Open({ id }: { id: string }) { usePublishBackgroundWorking(id); return null; }

it('draws the row of a thread with an open page as running while its background work goes on, and as it was told once the page closes', async () => {
  const task = backgroundWork({ id: 'slug', kind: 'subagent', label: 'Build slugify', state: 'running', item_id: 'slug-step' });
  const id = hold([userMessage('ask', 'Go', { turn: 'r1', author: ADA })], [turn('r1', { ordinal: 1, state: 'completed', inputId: 'in1', startedAt: at(0), completedAt: at(5) })],
    { thread: { display: executionDisplay('idle'), background: backgroundWake({ tasks: [task] }) } });
  const icon = <WorkingThreadStateIcon threadId={id} display={executionDisplay('idle')} />;
  const view = show(<>{icon}</>);
  // No page of the thread is open: the row says what it was told.
  expect(screen.getByRole('img', { name: i18n.t('state.idle') })).toBeVisible();
  view.rerender(<><Open id={id} />{icon}</>);
  expect(await screen.findByRole('img', { name: i18n.t('thread.header.workingInBackground') })).toBeVisible();
  view.rerender(<>{icon}</>);
  expect(await screen.findByRole('img', { name: i18n.t('state.idle') })).toBeVisible();
});
