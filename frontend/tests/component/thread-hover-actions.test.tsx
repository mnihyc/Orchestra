/** The common rows keep their order, exact native targets and person-anchored checkpoint. */
import { cleanup, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type * as Threads from '@/api/threads';
import type * as Source from '@/api/source';
import type * as ImmediateFork from '@/features/thread/ImmediateFork';
import { captureThreadRead } from '@/api/threadRead';
import { NOT_PICKING, TimelineContextValue, type TimelineContext } from '@/features/timeline/context';
import { AgentMessage } from '@/features/timeline/items/AgentMessage';
import { UserMessage } from '@/features/timeline/items/UserMessage';
import { TurnFooter } from '@/features/timeline/TurnFooter';
import { ViewCompactContext } from '@/features/workbench/Narrow';
import type { Snapshot } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import { useAppearance } from '@/lib/appearance';
import { threadWriter } from '@/realtime/stores/thread';
import { agentMessage, change, fileChange, threadInput, turn, userMessage } from '../doubles/thread-rows';
import { A, snapshot, summary } from '../unit/continuation-fixtures';
import { show } from './support';

const wire = vi.hoisted(() => ({ copy: vi.fn(), fork: vi.fn(), reveal: vi.fn(), retry: vi.fn<typeof Threads.retryTurn>(), send: vi.fn<typeof Threads.sendInput>(), checkpoint: vi.fn<(id: string) => Promise<Snapshot>>(), plan: vi.fn<typeof Source.planRestore>(), restore: vi.fn<typeof Source.restoreFiles>() }));
vi.mock('@/ui/clipboard', async (original) => ({ ...await original<object>(), copyText: wire.copy }));
vi.mock('@/features/thread/ImmediateFork', async (original) => ({
  ...await original<typeof ImmediateFork>(),
  useImmediateFork: () => ({ pending: false, start: wire.fork, confirmation: null }),
}));
vi.mock('@/features/workbench/openView', async (original) => ({ ...await original<object>(), revealView: wire.reveal }));
vi.mock('@/api/threads', async (original) => ({ ...await original<typeof Threads>(), retryTurn: wire.retry, sendInput: wire.send }));
vi.mock('@/api/source', async (original) => ({ ...await original<typeof Source>(), planRestore: wire.plan, restoreFiles: wire.restore, snapshotQuery: (id: string) => ({ queryKey: ['checkpoint', id], queryFn: () => wire.checkpoint(id) }) }));
const appearance = useAppearance.getState(); const themeBefore = document.documentElement.dataset.theme;
const ids: string[] = [];
afterEach(async () => { cleanup(); for (const id of ids.splice(0)) threadWriter.evict(id); vi.resetAllMocks(); useAppearance.setState(appearance);
  if (themeBefore === undefined) delete document.documentElement.dataset.theme; else document.documentElement.dataset.theme = themeBefore;
  await setLocale('en'); });

function draw(width: number, middle = false, checkpoint = true, state: 'completed' | 'failed' | 'interrupted' = 'completed', under: 'footer' | 'answer' = 'footer', detail: { hasChanges?: boolean; readOnly?: boolean; tokens?: number; mayWrite?: boolean } = {}) {
  const source = snapshot(); const id = source.thread.id; ids.push(id);
  const completed = { ...turn('hover-turn', { ordinal: 1, state, inputId: 'hover-input', ...(detail.tokens === undefined ? {} : { tokens: detail.tokens }), completedAt: '2026-10-01T10:00:12Z' }), before_snapshot_id: checkpoint ? 'before-person-message' : null };
  const person = { ...userMessage('hover-person', 'Fix this route', { author: source.thread.owner, turn: completed.id, inputId: completed.input_id }), continuation_id: A };
  if (person.kind !== 'user_message') throw new Error('The checkpoint belongs to the human input');
  const answer = { ...agentMessage('hover-answer', 'The route is fixed.', { turn: completed.id }), continuation_id: A };
  if (answer.kind !== 'agent_message') throw new Error('The answer is a message of the agent');
  const input = { ...threadInput(completed.input_id, 'Fix this route', { author: source.thread.owner, position: 'a', state: 'delivered' }), thread_id: id };
  const thread = { ...source.thread, state: 'idle' as const, current_turn_id: null, environment_permissions: detail.mayWrite === false ? ['files.view'] : ['files.view', 'files.manage'], can: { ...source.thread.can, fork: true } };
  threadWriter.reset(id, { ...source, thread, items: [person, ...(detail.hasChanges === true ? [{ ...fileChange('hover-edit', { turn: completed.id, changes: [change('src/route.ts', '-old\n+new')] }), continuation_id: A }] : []), answer], inputs: [input], turns: [completed,
    ...(middle ? [turn('later', { ordinal: 2, state: 'completed', inputId: 'later-input' })] : [])],
    prompt_summaries: [{ ...summary(input.id), author: source.thread.owner, total: 1, edit: { available: true, reason: null, detail: null } }] }, false, captureThreadRead(id));
  wire.send.mockResolvedValue({ input, seq: source.seq + 1 }); wire.retry.mockResolvedValue({ input, seq: source.seq + 1 }); wire.copy.mockResolvedValue(true);
  wire.checkpoint.mockImplementation(() => new Promise<Snapshot>(() => undefined));
  const context: TimelineContext = { threadId: id, threadName: thread.name, meId: source.thread.owner.id, detail: 'normal',
    layout: 'one', setLayout: () => undefined, canInteract: true, canManage: true, live: true, lit: null, selection: NOT_PICKING, readOnly: detail.readOnly === true };
  const view = show(<ViewCompactContext.Provider value={width === 400}><div style={{ width }}><TimelineContextValue.Provider value={context}>
    <UserMessage item={person} />{under === 'answer' ? <><AgentMessage item={answer} answer /><TurnFooter turnId={completed.id} inputItemId={person.id} answered /></> : <TurnFooter turnId={completed.id} inputItemId={person.id} />}
  </TimelineContextValue.Provider></div></ViewCompactContext.Provider>);
  return { ...view, id, completed, input };
}

for (const locale of ['en', 'zh-CN'] as const) for (const theme of ['light', 'dark'] as const) for (const width of [400, 1440]) {
  it(`keeps common controls in order and the restore on the request at ${locale}/${theme}/${width}`, async () => {
    await setLocale(locale); useAppearance.setState({ theme, resolvedTheme: theme }); document.documentElement.dataset.theme = theme;
    const view = draw(width);
    const person = view.container.querySelector<HTMLElement>('[data-hover-actions="person"]');
    const agent = view.container.querySelector<HTMLElement>('[data-hover-actions="turn"]');
    if (person === null || agent === null) throw new Error('Both messages retain their reserved action row');
    expect(within(person).getAllByRole('button').map((button) => button.getAttribute('aria-label'))).toEqual([
      i18n.t('messageVersions.edit'), i18n.t('timeline.actions.copy'), i18n.t('thread.turnActions.restoreBefore'), i18n.t('timeline.actions.more'),
    ]);
    expect(within(agent).getAllByRole('button').map((button) => button.getAttribute('aria-label'))).toEqual([
      i18n.t('thread.turnActions.copy'), i18n.t('timeline.footer.retry'), i18n.t('timeline.selection.forkNow'), i18n.t('thread.turnActions.more'),
    ]);
    expect(agent.querySelector('[data-restore-turn]')).toBeNull();
    expect(person).toHaveClass('min-h-(--control-sm)');
    if (width === 400) expect(person).toHaveAttribute('data-always-visible', 'true');
    else expect(person).toHaveClass('opacity-0', 'group-focus-within/item:opacity-100');
    await userEvent.click(within(agent).getByRole('button', { name: i18n.t('thread.turnActions.copy') }));
    expect(wire.copy).toHaveBeenCalledWith('Fix this route\n\nThe route is fixed.', i18n.t('thread.turnActions.copied'));
    await userEvent.click(within(person).getByRole('button', { name: i18n.t('thread.turnActions.restoreBefore') }));
    await waitFor(() => expect(wire.checkpoint).toHaveBeenCalledExactlyOnceWith('before-person-message'));
    expect(await screen.findByRole('dialog', { name: i18n.t('source.restore.titleTurn') })).toBeVisible();
    expect(wire.send).not.toHaveBeenCalled(); expect(wire.retry).not.toHaveBeenCalled();
  });
}

it('repeats the last completed input through the ordinary input and keeps Retry visible but blocked on a middle turn', async () => {
  const view = draw(400);
  await userEvent.click(screen.getByRole('button', { name: i18n.t('timeline.selection.forkNow') }));
  expect(wire.fork).toHaveBeenCalledExactlyOnceWith(view.completed.ordinal);
  await userEvent.click(screen.getByRole('button', { name: i18n.t('timeline.footer.retry') }));
  await waitFor(() => expect(wire.send).toHaveBeenCalledWith(expect.objectContaining({ threadId: view.id }), expect.objectContaining({ content: view.input.content, delivery: 'queue' })));
  expect(wire.retry).not.toHaveBeenCalled(); cleanup(); threadWriter.evict(view.id); wire.send.mockClear();
  draw(400, true);
  const retry = screen.getByRole('button', { name: i18n.t('timeline.footer.retry') });
  expect(retry).toHaveAttribute('aria-disabled', 'true');
  await userEvent.hover(retry); expect(await screen.findByRole('tooltip')).toHaveTextContent(i18n.t('thread.turnActions.retryMiddle'));
  await userEvent.click(retry); expect(wire.send).not.toHaveBeenCalled(); expect(wire.retry).not.toHaveBeenCalled();
});

it('explains an unavailable checkpoint and opens only that turn for per-file review', async () => {
  const view = draw(400, false, false);
  const review = screen.getByRole('button', { name: i18n.t('source.restore.review') });
  await userEvent.hover(review);
  expect(await screen.findByRole('tooltip')).toHaveTextContent(i18n.t('thread.turnActions.noCheckpoint'));
  await userEvent.click(review);
  expect(wire.reveal).toHaveBeenCalledExactlyOnceWith('changes', { thread: view.id, scope: 'turn', turn: view.completed.id });
  expect(wire.checkpoint).not.toHaveBeenCalled(); expect(wire.send).not.toHaveBeenCalled();
});

it.each(['failed', 'interrupted'] as const)('retries a middle %s turn through its existing native operation', async (state) => {
  const view = draw(400, true, true, state);
  const retry = screen.getByRole('button', { name: i18n.t('timeline.footer.retry') });
  expect(retry).not.toHaveAttribute('aria-disabled');
  await userEvent.click(retry);
  await waitFor(() => expect(wire.retry).toHaveBeenCalledWith(expect.objectContaining({ threadId: view.id }), view.completed.id, expect.any(String)));
  expect(wire.send).not.toHaveBeenCalled();
});

it('carries the toolbar of the turn on its answer: Copy, Retry, Fork, Restore, the time, and a menu that copies the whole turn', async () => {
  const view = draw(1440, false, true, 'completed', 'answer');
  const acts = view.container.querySelector<HTMLElement>('[data-item="hover-answer"] [data-hover-actions]');
  if (acts === null) throw new Error('The answer carries its toolbar');
  expect(within(acts).getAllByRole('button').flatMap((button) => button.getAttribute('aria-label') ?? [])).toEqual([
    i18n.t('timeline.actions.copy'), i18n.t('timeline.footer.retry'), i18n.t('timeline.selection.forkNow'), i18n.t('source.restore.open'), i18n.t('timeline.actions.more'),
  ]);
  expect(acts.querySelector('[data-turn-figures="hover-turn"]')).not.toBeNull();
  // The turn has no second toolbar under it: the person's and the answer's are the only two.
  expect(view.container.querySelectorAll('[data-hover-actions]')).toHaveLength(2);
  await userEvent.click(within(acts).getByRole('button', { name: i18n.t('timeline.footer.retry') }));
  await waitFor(() => expect(wire.send).toHaveBeenCalledWith(expect.objectContaining({ threadId: view.id }), expect.objectContaining({ content: view.input.content, delivery: 'queue' })));
  await userEvent.click(within(acts).getByRole('button', { name: i18n.t('timeline.actions.more') }));
  await userEvent.click(await screen.findByRole('menuitem', { name: i18n.t('thread.turnActions.copy') }));
  expect(wire.copy).toHaveBeenCalledWith('Fix this route\n\nThe route is fixed.', i18n.t('thread.turnActions.copied'));
});

it.each(['en', 'zh-CN'] as const)('offers the visible message actions by name in the same menu in %s', async (locale) => {
  await setLocale(locale);
  const view = draw(400);
  const person = view.container.querySelector<HTMLElement>('[data-hover-actions="person"]');
  const agent = view.container.querySelector<HTMLElement>('[data-hover-actions="turn"]');
  if (person === null || agent === null) throw new Error('Both action rows are present');
  const user = userEvent.setup();
  await user.click(within(person).getByRole('button', { name: i18n.t('timeline.actions.more') }));
  const personMenu = screen.getByRole('menu');
  for (const key of ['timeline.actions.copy', 'messageVersions.edit', 'thread.turnActions.restoreBefore'] as const) {
    expect(within(personMenu).getByRole('menuitem', { name: i18n.t(key) })).toBeVisible();
  }
  await user.keyboard('{Escape}');
  await user.click(within(agent).getByRole('button', { name: i18n.t('thread.turnActions.more') }));
  const agentMenu = screen.getByRole('menu');
  for (const key of ['thread.turnActions.copy', 'timeline.footer.retry', 'timeline.selection.forkNow'] as const) {
    expect(within(agentMenu).getByRole('menuitem', { name: i18n.t(key) })).toBeVisible();
  }
  await user.click(within(agentMenu).getByRole('menuitem', { name: i18n.t('thread.turnActions.copy') }));
  expect(wire.copy).toHaveBeenCalledWith('Fix this route\n\nThe route is fixed.', i18n.t('thread.turnActions.copied'));
});


it.each([false, true])('names Review changes in the menu and keeps its read-only refusal consistent (%s)', async (readOnly) => {
  const view = draw(400, false, false, 'completed', 'footer', { readOnly });
  const person = view.container.querySelector<HTMLElement>('[data-hover-actions="person"]');
  if (person === null) throw new Error('The request has its action row');
  const user = userEvent.setup();
  const icon = within(person).getByRole('button', { name: i18n.t('source.restore.review') });
  await user.click(within(person).getByRole('button', { name: i18n.t('timeline.actions.more') }));
  const entry = screen.getByRole('menuitem', { name: i18n.t('source.restore.review') });
  if (readOnly) {
    expect(entry).toHaveAttribute('aria-disabled', 'true');
    expect(icon).toHaveAttribute('aria-disabled', 'true');
    await user.click(entry); expect(wire.reveal).not.toHaveBeenCalled();
  } else {
    expect(entry).not.toHaveAttribute('aria-disabled', 'true');
    await user.click(entry);
    expect(wire.reveal).toHaveBeenCalledExactlyOnceWith('changes', { thread: view.id, scope: 'turn', turn: view.completed.id });
  }
  expect(wire.checkpoint).not.toHaveBeenCalled();
});

it('keeps the named file-based restore when a changed turn has no whole-directory checkpoint', async () => {
  const view = draw(400, false, false, 'completed', 'footer', { hasChanges: true });
  const person = view.container.querySelector<HTMLElement>('[data-hover-actions="person"]');
  if (person === null) throw new Error('The request has its action row');
  expect(within(person).getByRole('button', { name: i18n.t('thread.turnActions.restoreBefore') })).not.toHaveAttribute('aria-disabled', 'true');
  await userEvent.click(within(person).getByRole('button', { name: i18n.t('timeline.actions.more') }));
  expect(screen.getByRole('menuitem', { name: i18n.t('thread.turnActions.restoreBefore') })).not.toHaveAttribute('aria-disabled', 'true');
  expect(wire.checkpoint).not.toHaveBeenCalled();
});

it.each(['en', 'zh-CN'] as const)('offers each answer shortcut by name in the answer menu and uses its original turn in %s', async (locale) => {
  await setLocale(locale);
  const view = draw(400, false, true, 'completed', 'answer');
  const row = view.container.querySelector<HTMLElement>('[data-item="hover-answer"] [data-hover-actions]');
  if (row === null) throw new Error('The answer has an action row');
  const user = userEvent.setup();
  const openMenu = async () => {
    await user.click(within(row).getByRole('button', { name: i18n.t('timeline.actions.more') }));
    return within(await screen.findByRole('menu'));
  };
  const menu = await openMenu();
  for (const key of ['timeline.actions.copy', 'timeline.footer.retry', 'timeline.selection.forkNow', 'source.restore.open'] as const) {
    expect(menu.getByRole('menuitem', { name: i18n.t(key) })).toBeVisible();
  }
  await user.click(menu.getByRole('menuitem', { name: i18n.t('timeline.footer.retry') }));
  await waitFor(() => expect(wire.send).toHaveBeenCalledWith(expect.objectContaining({ threadId: view.id }), expect.objectContaining({ content: view.input.content })));
  await user.click((await openMenu()).getByRole('menuitem', { name: i18n.t('timeline.selection.forkNow') }));
  expect(wire.fork).toHaveBeenCalledWith(view.completed.ordinal);
  await user.click((await openMenu()).getByRole('menuitem', { name: i18n.t('source.restore.open') }));
  await waitFor(() => expect(wire.checkpoint).toHaveBeenCalledWith('before-person-message'));
});

it('opens the same turn figures from the answer menu and keeps unavailable changes disabled', async () => {
  const view = draw(1440, false, false, 'completed', 'answer', { readOnly: true, tokens: 400 });
  const row = view.container.querySelector<HTMLElement>('[data-item="hover-answer"] [data-hover-actions]');
  if (row === null) throw new Error('The answer has an action row');
  const user = userEvent.setup();
  expect(within(row).getByRole('button', { name: i18n.t('source.restore.review') })).toHaveAttribute('aria-disabled', 'true');
  await user.click(within(row).getByRole('button', { name: i18n.t('timeline.actions.more') }));
  const menu = within(screen.getByRole('menu'));
  expect(menu.getByRole('menuitem', { name: i18n.t('source.restore.review') })).toHaveAttribute('aria-disabled', 'true');
  expect(menu.getByRole('menuitem', { name: i18n.t('timeline.footer.retry') })).toHaveAttribute('aria-disabled', 'true');
  await user.click(menu.getByRole('menuitem', { name: i18n.t('statusItems.items.usage') }));
  expect(await screen.findByRole('dialog', { name: i18n.t('timeline.figures.title', { ordinal: view.completed.ordinal }) })).toBeVisible();
});

describe('retrying a turn that changed files', () => {
  const plan = { preflight_id: 'plan-1', paths: [{ path: 'src/route.ts', later_change: false }], undo_available: true, blockers: [], form: { kind: 'whole' }, options: {} } as never;
  const retryButton = () => screen.getByRole('button', { name: i18n.t('timeline.footer.retry') });

  it('retries at once, with no menu, when the turn changed no file', async () => {
    const view = draw(1440, false, true, 'failed');
    await userEvent.click(retryButton());
    await waitFor(() => expect(wire.retry).toHaveBeenCalledWith(expect.objectContaining({ threadId: view.id }), view.completed.id, expect.any(String)));
    expect(screen.queryByRole('menu')).toBeNull(); expect(wire.plan).not.toHaveBeenCalled();
  });

  it('offers to keep the files or to restore them first, and keeping leaves them alone', async () => {
    const view = draw(1440, false, true, 'failed', 'footer', { hasChanges: true });
    await userEvent.click(retryButton());
    const menu = within(await screen.findByRole('menu'));
    expect(menu.getAllByRole('menuitem').map((item) => item.textContent)).toEqual([i18n.t('timeline.footer.retryKeep'), i18n.t('timeline.footer.retryRestore', { count: 1 })]);
    expect(wire.retry).not.toHaveBeenCalled();
    await userEvent.click(menu.getByRole('menuitem', { name: i18n.t('timeline.footer.retryKeep') }));
    await waitFor(() => expect(wire.retry).toHaveBeenCalledWith(expect.objectContaining({ threadId: view.id }), view.completed.id, expect.any(String)));
    expect(wire.plan).not.toHaveBeenCalled(); expect(wire.restore).not.toHaveBeenCalled();
  });

  it('puts the files back through the turn\'s recording and then retries', async () => {
    const view = draw(1440, false, true, 'failed', 'footer', { hasChanges: true });
    wire.plan.mockResolvedValue(plan); wire.restore.mockResolvedValue({ id: 'restore-job', state: 'succeeded' } as never);
    await userEvent.click(retryButton());
    await userEvent.click(within(await screen.findByRole('menu')).getByRole('menuitem', { name: i18n.t('timeline.footer.retryRestore', { count: 1 }) }));
    await waitFor(() => expect(wire.retry).toHaveBeenCalledWith(expect.objectContaining({ threadId: view.id }), view.completed.id, expect.any(String)));
    expect(wire.plan).toHaveBeenCalledWith(expect.any(String), 'before-person-message', {});
    expect(wire.restore).toHaveBeenCalledWith(expect.any(String), 'plan-1', expect.any(String));
    expect(wire.restore.mock.invocationCallOrder[0]).toBeLessThan(wire.retry.mock.invocationCallOrder[0] ?? 0);
  });

  it('retries at once, its tooltip saying the files stay, where the person may not restore them', async () => {
    const view = draw(1440, false, true, 'failed', 'footer', { hasChanges: true, mayWrite: false });
    await userEvent.hover(retryButton());
    expect(await screen.findByRole('tooltip')).toHaveTextContent(`${i18n.t('timeline.footer.retry')} · ${i18n.t('timeline.footer.filesStay')}`);
    await userEvent.click(retryButton());
    await waitFor(() => expect(wire.retry).toHaveBeenCalledWith(expect.objectContaining({ threadId: view.id }), view.completed.id, expect.any(String)));
    expect(screen.queryByRole('menu')).toBeNull(); expect(wire.plan).not.toHaveBeenCalled();
  });
});
