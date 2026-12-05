/** A run of work that went on in the background is one piece on the screen: one line of work, each wake a step, one end card, and a head that says it still works. */
import { useImperativeHandle } from 'react';
import { cleanup, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type * as Personal from '@/api/personal';
import type * as Live from '@/realtime/live';
import { client } from '@/api/client';
import { captureThreadRead } from '@/api/threadRead';
import { Timeline } from '@/features/timeline/Timeline';
import { StatusLine } from '@/features/timeline/StatusLine';
import { i18n, setLocale } from '@/i18n';
import { useAppearance } from '@/lib/appearance';
import { threadWriter } from '@/realtime/stores/thread';
import type { VirtualListProps } from '@/ui/VirtualList';
import { me, userRef } from '../doubles/fixtures';
import { backgroundWake, backgroundWork } from '../doubles/background-wake';
import { executionDisplay } from '../doubles/thread-display';
import { usePublishBackgroundWorking } from '@/features/thread/backgroundWorking';
import { WorkingThreadStateIcon } from '@/features/thread/WorkingThreadStateIcon';
import { agentMessage, command, turn, userMessage } from '../doubles/thread-rows';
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
const ADA = userRef(me(1, 'ada', 'Ada Lovelace'));

/** A turn that ended with the given background tasks still running and no turn after it. */
function held(kinds: ('subagent' | 'command')[]): string {
  const tasks = kinds.map((kind, index) => backgroundWork({ id: `t${index}`, kind, label: `Task ${index}`, state: 'running', item_id: `step-${index}`, turn_id: 'r1' }));
  const source = snapshot(); const id = source.thread.id; ids.push(id);
  const items = [userMessage('ask', 'Go', { turn: 'r1', author: ADA }), command('c1', { command: 'ls', output: '', exit: 0, turn: 'r1' }), agentMessage('say', 'Started.', { turn: 'r1' })]
    .map((item, index) => ({ ...item, thread_id: id, continuation_id: A, seq_created: index + 1, seq_updated: index + 1 }));
  threadWriter.reset(id, { ...source, thread: { ...source.thread, state: 'idle', current_turn_id: null, display: executionDisplay('idle'), background: backgroundWake({ tasks }) },
    turns: [turn('r1', { ordinal: 1, state: 'completed', inputId: 'in1', startedAt: at(0), completedAt: at(5) })], items }, false, captureThreadRead(id));
  return id;
}

const cases: [string, ('subagent' | 'command')[], boolean, boolean][] = [
  ['sub-agents only', ['subagent'], true, true],
  ['commands only', ['command'], false, false],
  ['both at once', ['subagent', 'command'], true, true],
];

for (const [name, kinds, working, withheld] of cases) it(`${name}: the status line, the mark and the end card follow the sub-agents alone`, async () => {
  const id = held(kinds);
  const view = show(<><Timeline threadId={id} item={null} empty={null} /><StatusLine threadId={id} /></>);
  await screen.findByText('Go');
  const line = await waitFor(() => { const found = view.container.querySelector<HTMLElement>('[data-status-line]'); if (found === null) throw new Error('waiting'); return found; });
  if (kinds.includes('subagent')) expect(line).toHaveTextContent(i18n.t('thread.now.subagents', { count: 1 }));
  if (kinds.includes('command')) expect(line).toHaveTextContent(i18n.t('thread.now.commands', { count: 1 }));
  expect(line.querySelector('.animate-spin') !== null).toBe(working);
  expect(view.container.querySelectorAll('[data-footer]')).toHaveLength(withheld ? 0 : 1);
  cleanup();
  const icon = show(<><Open id={id} /><WorkingThreadStateIcon threadId={id} display={executionDisplay('idle')} /></>);
  const mark = await icon.findByRole('img', { name: working ? i18n.t('thread.header.workingInBackground') : i18n.t('state.idle') });
  expect(mark).toBeVisible();
});

function Open({ id }: { id: string }) { usePublishBackgroundWorking(id); return null; }
