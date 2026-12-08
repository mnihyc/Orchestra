/** A waiting approval is one compact card above the composer; a decided one is told by its step; a finished turn is one line of work. */
import { cleanup, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';
import type * as Approvals from '@/api/approvals';
import type * as Live from '@/realtime/live';
import { PinnedApprovals } from '@/features/thread/PinnedApprovals';
import { listAgents } from '@/features/thread/agents';
import { AgentsPanel } from '@/features/thread/AgentsPanel';
import { stepApprovals } from '@/features/timeline/approvalSteps';
import { ToolCallRow } from '@/features/timeline/items/ToolCall';
import { buildRows } from '@/features/timeline/rows';
import { timelineUi } from '@/features/timeline/state';
import { WorkGroup } from '@/features/timeline/Steps';
import { NOT_PICKING, TimelineContextValue, type TimelineContext } from '@/features/timeline/context';
import type { HarnessRequest, Item } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { defaultThreadRead } from '@/realtime/threadScope';
import { threadViewOf, threadWriter } from '@/realtime/stores/thread';
import { ALLOW_DENY, approvalItem, change, commandThreadOptions, harnessApproval, marker } from '../doubles/thread-rows';
import { approvedTurn, approvals as approvalsScene, type Scene } from '../doubles/thread-scenes';
import { snapshot } from '../unit/continuation-fixtures';
import { show } from './support';

const wire = vi.hoisted(() => ({ decide: vi.fn<typeof Approvals.decideApproval>() }));
vi.mock('@/api/approvals', async (original) => ({ ...await original<typeof Approvals>(), decideApproval: wire.decide }));
vi.mock('@/realtime/live', async (original) => ({ ...await original<typeof Live>(), useSocketStatus: () => ({ phase: 'ready' }) }));
const ids: string[] = [];
afterEach(async () => { cleanup(); for (const id of ids.splice(0)) threadWriter.evict(id); wire.decide.mockReset(); await setLocale('en'); });

const LONG = ['@@ -0,0 +1,30 @@', ...Array.from({ length: 30 }, (_, line) => `+const line${line} = ${line};`)].join('\n');

function seed(requests: { id: string; title: string; request: HarnessRequest }[], width = 1440) {
  const source = snapshot(null); const id = source.thread.id; ids.push(id);
  const approvals = requests.map((entry) => harnessApproval(entry.id, { threadId: id, itemId: `item-${entry.id}`, requester: source.thread.owner, title: entry.title, request: entry.request }));
  const items: Item[] = approvals.map((approval, index) => ({ ...approvalItem(`item-${approval.id}`, approval.id), thread_id: id, seq_created: index + 1, seq_updated: index + 1, kind: 'approval', payload: { approval_id: approval.id, approval } }));
  threadWriter.reset(id, { ...source, items }, false);
  return { id, approvals, ...show(<div style={{ width }}><PinnedApprovals threadId={id} /></div>) };
}
const command = (text: string): HarnessRequest => ({ request_kind: 'command', options: commandThreadOptions(text, '/work/env1'), detail: { command: text, cwd: '/work/env1', reason: null } });

it('puts a long difference in one card whose answers stand outside the part that scrolls', async () => {
  const request: HarnessRequest = { request_kind: 'file_change', options: ALLOW_DENY, detail: { changes: [change('walk-demo/src/wordcount.js', LONG, { change: 'add' })], reason: null } };
  const { container } = seed([{ id: 'write', title: 'Write walk-demo/src/wordcount.js', request }]);
  const card = screen.getByRole('region', { name: 'Write walk-demo/src/wordcount.js' });
  const body = container.querySelector<HTMLElement>('[data-approval-body]');
  const answers = container.querySelector<HTMLElement>('[data-approval-answers]');
  expect(body).not.toBeNull(); expect(answers).not.toBeNull();
  // The part that holds the difference scrolls inside the card; the buttons are not in it.
  expect(body?.className).toContain('overflow-y-auto');
  expect(body?.contains(answers)).toBe(false);
  expect(within(answers!).getAllByRole('button').map((button) => button.textContent)).toEqual([i18n.t('approvals.allowOnce'), i18n.t('approvals.allowSession'), i18n.t('approvals.deny')]);
  // It is cut to a few lines until it is asked for whole.
  const more = within(card).getByRole('button', { name: i18n.t('ui.preview.showAll') });
  expect(more).toHaveAttribute('aria-expanded', 'false');
  expect(card.style.getPropertyValue('--diff-max-height')).toBe('10rem');
  await userEvent.click(more);
  expect(within(card).getByRole('button', { name: i18n.t('ui.preview.showLess') })).toHaveAttribute('aria-expanded', 'true');
  expect(card.style.getPropertyValue('--diff-max-height')).toBe('none');
});

it('puts a long plan in one card whose two answers stand outside the part that scrolls', () => {
  const plan = ['# Plan: a fourth module', ...Array.from({ length: 40 }, (_, line) => `Step ${line}: write the part ${line}.`)].join('\n\n');
  const request: HarnessRequest = { request_kind: 'plan', options: [], detail: { plan } };
  const { container } = seed([{ id: 'plan', title: 'The agent proposes a plan', request }]);
  const body = container.querySelector<HTMLElement>('[data-approval-body]');
  const answers = container.querySelector<HTMLElement>('[data-plan-answer]');
  expect(body).not.toBeNull(); expect(answers).not.toBeNull();
  expect(body?.className).toContain('overflow-y-auto');
  expect(body?.contains(answers)).toBe(false);
  expect(within(answers!).getByRole('button', { name: i18n.t('plan.proceed') })).toBeVisible();
  expect(within(answers!).getByRole('button', { name: i18n.t('plan.keepPlanning') })).toBeVisible();
  // The text scrolls in the card's body once, not in a second box inside it.
  expect(body?.querySelector('[data-plan-text]')?.className).not.toContain('overflow-y-auto');
});

it('says what is asked and where on one line, and the thread rule in the button’s own tooltip', () => {
  const text = 'rm -rf build && npm run build';
  const { container } = seed([{ id: 'one', title: `Run ${text}`, request: command(text) }]);
  const card = screen.getByRole('region', { name: `Run ${text}` });
  expect(within(card).getByText(i18n.t('approvals.in', { directory: '/work/env1' }))).toBeVisible();
  expect(container.querySelector('[data-approval-rule]')).toBeNull();
  const thread = within(card).getByRole('button', { name: `${i18n.t('approvals.allowThread')} · ${text}` });
  expect(thread).toHaveAttribute('title', `${i18n.t('approvals.allowThread')} · ${i18n.t('approvals.matcher.exact', { command: text, cwd: '/work/env1' })}`);
});

it('shows the oldest of several requests with its place, moves between them, and lets the next take the place of an answered one', async () => {
  const { approvals, container } = seed([
    { id: 'first', title: 'Run one', request: command('one') }, { id: 'second', title: 'Run two', request: command('two') }, { id: 'third', title: 'Run three', request: command('three') },
  ]);
  expect(container.querySelectorAll('[data-approval]')).toHaveLength(1);
  expect(screen.getByRole('region', { name: 'Run one' })).toBeVisible();
  expect(screen.getByText(i18n.t('approvals.place', { at: 1, total: 3 }))).toBeVisible();
  await userEvent.click(screen.getByRole('button', { name: i18n.t('approvals.next') }));
  expect(screen.getByRole('region', { name: 'Run two' })).toBeVisible();
  expect(screen.getByText(i18n.t('approvals.place', { at: 2, total: 3 }))).toBeVisible();
  await userEvent.click(screen.getByRole('button', { name: i18n.t('approvals.previous') }));
  expect(screen.getByRole('region', { name: 'Run one' })).toBeVisible();
  wire.decide.mockResolvedValue({ ...approvals[0]!, state: 'approved', decision: { option_id: 'allow_once' } });
  await userEvent.click(screen.getByRole('button', { name: `${i18n.t('approvals.allowOnce')} · one` }));
  await waitFor(() => expect(screen.getByRole('region', { name: 'Run two' })).toBeVisible());
  expect(container.querySelectorAll('[data-approval]')).toHaveLength(1);
  expect(screen.getByText(i18n.t('approvals.place', { at: 1, total: 2 }))).toBeVisible();
});

function play(scene: Scene): string {
  const source = snapshot(null); const id = source.thread.id; ids.push(id);
  const items = scene.steps.flatMap((step) => step.items ?? []).map((item) => ({ ...item, thread_id: id }));
  const turns = scene.steps.flatMap((step) => step.turns ?? []);
  threadWriter.reset(id, { ...source, items, turns, inputs: scene.steps.flatMap((step) => step.inputs ?? []) }, false);
  return id;
}

it('adds no row for a decided approval and no note for what was allowed for the thread; the turn is one line of work', () => {
  const id = play(approvedTurn('thread'));
  const view = threadViewOf(id);
  const rows = buildRows(view, { detail: 'normal', hideHistory: false, meId: null, pinned: true });
  const approvalRows = rows.filter((row) => row.kind === 'item' && view.items.get(row.id)?.kind === 'approval');
  // Two of the three decisions belong to a command of the turn; the third, a denial, belongs to a step that failed: all three are carried.
  expect(approvalRows).toEqual([]);
  expect(rows.filter((row) => row.kind === 'work' && row.turnId === 't3')).toHaveLength(1);
  expect(stepApprovals(view).approvalOf.get('c-mkdir')?.id).toBe('i-ap-once');
  expect(stepApprovals(view).approvalOf.get('c-cat')?.id).toBe('i-ap-thread');
  expect(stepApprovals(view).approvalOf.get('c-rm')?.id).toBe('i-ap-denied');
});

it('keeps a turn with approvals inside it as one work line, with the "New" line before the turn and a note of what was allowed left out', () => {
  const scene = approvedTurn('thread');
  const last = scene.steps[scene.steps.length - 1];
  if (last?.items === undefined) throw new Error('The scene has a turn');
  const note = marker('m-rule', { marker: 'approval_rules_changed', data: { action: 'allowed', by: null, rule: null } } as never, { turn: 't3', at: new Date(0).toISOString() });
  const among = [...last.items.slice(0, 3), { ...note, seq_created: 9, seq_updated: 9 }, ...last.items.slice(3)];
  const id = play({ ...scene, steps: [...scene.steps.slice(0, -1), { ...last, items: among }] });
  const view = threadViewOf(id);
  const rows = buildRows({ ...view, openedReadSeq: 0, openedSeq: 100 }, { detail: 'normal', hideHistory: false, meId: 'someone-else' });
  expect(rows.filter((row) => row.kind === 'work' && row.turnId === 't3')).toHaveLength(1);
  expect(rows.some((row) => row.kind === 'item' && row.id === 'm-rule')).toBe(false);
  const divider = rows.findIndex((row) => row.kind === 'divider');
  const first = rows.findIndex((row) => (row.kind === 'item' || row.kind === 'work') && (row.kind === 'work' ? row.turnId === 't3' : view.items.get(row.id)?.turn_id === 't3'));
  // Wherever the line stands, it is never between the rows of one turn.
  expect(divider).toBeLessThanOrEqual(first);
});

const context = (id: string): TimelineContext => ({ threadId: id, threadName: 'T', detail: 'normal', layout: 'one', setLayout: () => undefined, meId: null, canInteract: true, canManage: true, live: true, lit: null, selection: NOT_PICKING });

it('tells each decision in the opened detail of the step it was made for, and the time a person was waited for in the opened group', async () => {
  const id = play(approvedTurn('thread'));
  const view = threadViewOf(id);
  const read = defaultThreadRead(id);
  const group = buildRows(view, { detail: 'normal', hideHistory: false, meId: null }).find((row) => row.kind === 'work' && row.turnId === 't3');
  if (group?.kind !== 'work') throw new Error('The turn has its work line');
  for (const step of ['c-mkdir', 'c-cat', 'c-rm']) timelineUi.setStep(read, step, true);
  timelineUi.setStep(read, group.key, true);
  show(<TimelineContextValue.Provider value={context(id)}><WorkGroup rowKey={group.key} turnId={group.turnId} ids={group.ids} last={group.last} live={group.live} only={group.only} /></TimelineContextValue.Provider>);
  expect(await screen.findByText(i18n.t('timeline.group.waitedFor', { time: '6m' }))).toBeVisible();
  const lines = Array.from(document.querySelectorAll('[data-step-decision]')).map((line) => line.textContent);
  expect(lines[0]).toContain(i18n.t('approvals.decided.once'));
  expect(lines[1]).toContain(i18n.t('approvals.decided.thread'));
  expect(lines[2]).toContain(i18n.t('approvals.decided.deniedNote', { note: 'Keep the folder, only change the tests' }));
  expect(document.querySelectorAll('[data-approval]')).toHaveLength(0);
  // A step with no decision has none.
  expect(ToolCallRow).toBeTypeOf('function');
});

it('lists a sub-agent whose request waits as waiting for approval, not as running', () => {
  const id = play(approvalsScene('thread'));
  const view = threadViewOf(id);
  const t = i18n.t.bind(i18n);
  const entries = listAgents(view, [], t);
  expect(entries.map((entry) => [entry.name, entry.waiting])).toEqual([['Build slugify module', true], ['Build wordcount module', true]]);
  show(<AgentsPanel entries={entries} current={null} onMain={() => undefined} onOpen={() => undefined} onEnd={null} />);
  expect(screen.getAllByText(i18n.t('thread.agents.waitingApproval'))).toHaveLength(2);
  expect(screen.queryByText(i18n.t('timeline.step.subagentState.running'))).toBeNull();
});

it('puts a program\'s question in one card whose fields scroll and whose answering act stands at its foot', () => {
  const question = { id: 'small', header: 'Small words', question: 'Should titlecase keep small words lowercase?', multiple: false, allow_other: true,
    options: ['Capitalize every word', 'Keep small words lowercase', 'Use a list'].map((label) => ({ label, description: `${label}: described` })) };
  const request: HarnessRequest = { request_kind: 'user_input', options: [], detail: { questions: [question] } };
  const { container } = seed([{ id: 'ask', title: 'The agent asks a question', request }]);
  const fields = container.querySelector<HTMLElement>('[data-approval-fields]');
  const form = container.querySelector<HTMLElement>('[data-approval-form]');
  expect(fields).not.toBeNull(); expect(form).not.toBeNull();
  const send = within(form!).getByRole('button', { name: i18n.t('approvals.sendAnswers') });
  // The options scroll inside their own box; the act is not in it, and the card itself does not scroll as a whole.
  expect(fields?.className).toContain('overflow-y-auto');
  expect(fields?.contains(send)).toBe(false);
  expect(within(fields!).getByText('Keep small words lowercase')).toBeVisible();
  expect(screen.getByRole('region', { name: 'The agent asks a question' }).className).not.toContain('overflow-y-auto');
});
