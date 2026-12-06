/** A sub-agent's row leads with its task and says "Waiting for you"; its own view has its own status line; a running command shows no empty box. */
import { cleanup, screen, within } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import type * as Live from '@/realtime/live';
import { AgentStatusLine } from '@/features/timeline/StatusLine';
import { ToolCallRow } from '@/features/timeline/items/ToolCall';
import { timelineUi } from '@/features/timeline/state';
import { NOT_PICKING, TimelineContextValue, type TimelineContext } from '@/features/timeline/context';
import type { Item } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { defaultThreadRead } from '@/realtime/threadScope';
import { threadViewOf, threadWriter } from '@/realtime/stores/thread';
import { backgroundWake, backgroundWork } from '../doubles/background-wake';
import { command, toolCall } from '../doubles/thread-rows';
import { approvals as approvalsScene, type Scene } from '../doubles/thread-scenes';
import { snapshot } from '../unit/continuation-fixtures';
import { show } from './support';

vi.mock('@/realtime/live', async (original) => ({ ...await original<typeof Live>(), useSocketStatus: () => ({ phase: 'ready' }) }));
const ids: string[] = [];
afterEach(async () => { cleanup(); for (const id of ids.splice(0)) { timelineUi.forget(id); threadWriter.evict(id); } await setLocale('en'); });

function play(scene: Scene, more: Item[] = []): string {
  const source = snapshot(null); const id = source.thread.id; ids.push(id);
  const items = [...scene.steps.flatMap((step) => step.items ?? []), ...more].map((item) => ({ ...item, thread_id: id }));
  threadWriter.reset(id, { ...source, items, turns: scene.steps.flatMap((step) => step.turns ?? []), inputs: scene.steps.flatMap((step) => step.inputs ?? []) }, false);
  return id;
}
const context = (id: string): TimelineContext => ({ threadId: id, threadName: 'T', detail: 'normal', layout: 'one', setLayout: () => undefined, meId: null, canInteract: true, canManage: true, live: true, lit: null, selection: NOT_PICKING });
const row = (id: string, item: string) => show(<TimelineContextValue.Provider value={context(id)}><ToolCallRow threadId={id} id={item} /></TimelineContextValue.Provider>);

it('leads a sub-agent row with its task and the kind small after it, and reads Waiting for you while its request waits', () => {
  const id = play(approvalsScene('thread'));
  row(id, 't-sub-slug');
  const lane = document.querySelector<HTMLElement>('[data-subagent-row="t-sub-slug"]');
  expect(lane).not.toBeNull();
  const task = lane!.querySelector('[data-subagent-task]');
  const kind = lane!.querySelector('[data-subagent-role]');
  expect(task).toHaveTextContent('Build slugify module');
  expect(kind).toHaveTextContent('general-purpose');
  // The task comes first in the row.
  expect(task!.compareDocumentPosition(kind!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  const waiting = lane!.querySelector('[data-subagent-waiting]');
  expect(waiting).toHaveTextContent(i18n.t('thread.agents.waitingApproval'));
  expect(i18n.t('thread.agents.waitingApproval')).toBe(i18n.t('composer.row.waitingForYou'));
  expect(within(lane!).getByRole('button', { name: new RegExp(i18n.t('composer.row.waitingForYou')) })).toBeVisible();
});

it('says the sub-agent’s own state in its view, and names the Stop for what it stops', () => {
  const id = play(approvalsScene('thread'));
  const step = threadViewOf(id).items.get('t-sub-slug');
  show(<AgentStatusLine threadId={id} step={step} />);
  const line = document.querySelector('[data-agent-status]');
  expect(line).toHaveTextContent(i18n.t('composer.row.waitingForYou'));
  expect(line).not.toHaveTextContent('Step');
});

it('says one thing of a sub-agent whose step was closed while the roster of background work says it runs: its foot and its row both say running', () => {
  const closed = { ...toolCall('t-bg', { kind: 'subagent', child_stream: 'sub:bg', name: 'Build slugify', prompt: 'Build it', role: null, state: 'completed' }, { turn: 't3', title: 'Build slugify', status: 'completed', durationMs: 5_000 }), seq_created: 98, seq_updated: 98 };
  const source = snapshot(null); const id = source.thread.id; ids.push(id);
  const roster = backgroundWake({ tasks: [backgroundWork({ id: 'bg-1', item_id: 't-bg', turn_id: 't3', kind: 'subagent', label: 'Build slugify', state: 'running' })] });
  threadWriter.reset(id, { ...source, thread: { ...source.thread, background: roster }, items: [{ ...closed, thread_id: id }] }, false);
  const view = show(<TimelineContextValue.Provider value={context(id)}><AgentStatusLine threadId={id} step={threadViewOf(id).items.get('t-bg')} /><ToolCallRow threadId={id} id="t-bg" /></TimelineContextValue.Provider>);
  expect(view.container.querySelector('[data-agent-status]')).toHaveTextContent(i18n.t('state.running'));
  const label = view.container.querySelector('[data-subagent-row="t-bg"] button')?.getAttribute('aria-label') ?? '';
  expect(label).toContain(i18n.t('timeline.step.subagentState.running'));
  expect(label).not.toContain(i18n.t('timeline.step.subagentState.completed'));
});

it('shows no empty Output box for a command that runs and has printed nothing: it says it runs, with its time', () => {
  const running = { ...command('c-run', { turn: 't3', command: 'sleep 120', status: 'in_progress', durationMs: null, at: new Date(Date.now() - 58_000).toISOString() }), seq_created: 99, seq_updated: 99 };
  const id = play({ steps: [], approvals: [], outputs: {} }, [running]);
  timelineUi.setStep(defaultThreadRead(id), 'c-run', true);
  row(id, 'c-run');
  expect(screen.queryByRole('group', { name: i18n.t('timeline.command.output') })).toBeNull();
  expect(screen.queryByLabelText(i18n.t('timeline.command.output'))).toBeNull();
  const line = document.querySelector('[data-command-running]');
  expect(line).toHaveTextContent(/^Running · 5\d s$|^Running · 58s$|^Running · 1m/);
});

it('puts the box in once there is output', () => {
  const running = { ...command('c-run', { turn: 't3', command: 'seq 3', status: 'in_progress', durationMs: null, output: '1\n2\n' }), seq_created: 99, seq_updated: 99 };
  const id = play({ steps: [], approvals: [], outputs: {} }, [running]);
  timelineUi.setStep(defaultThreadRead(id), 'c-run', true);
  row(id, 'c-run');
  expect(screen.getByLabelText(i18n.t('timeline.command.output'))).toHaveTextContent('1 2');
  expect(document.querySelector('[data-command-running]')).toBeNull();
});
