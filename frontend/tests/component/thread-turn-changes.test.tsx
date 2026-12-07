/** Every screen says the same about what a turn changed: one count, the same words, the figures of the turn and not of its last edit. */
import type { ReactNode } from 'react';
import { cleanup, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';
import type * as Workspace from '@/api/workspace';
import type { WorkspaceAccess } from '@/features/files/door';
import { accountRows, accountTotals } from '@/features/inspector/changesAccount';
import { ChangesView } from '@/features/inspector/Changes';
import { ChangesButton } from '@/features/thread/ChangesButton';
import { describeWork, summarize } from '@/features/timeline/Steps';
import { observationOf, partialReason, scopeCoverage, turnChanges, turnFilesLabel, workFilesLabel } from '@/features/timeline/turnChanges';
import { changeTotals } from '@/features/workbench/Summaries';
import { captureThreadRead } from '@/api/threadRead';
import type { EnvironmentChange } from '@/generated/api-types';
import { threadWriter } from '@/realtime/stores/thread';
import { i18n, setLocale } from '@/i18n';
import { AT, change, fileChange, marker, turn } from '../doubles/thread-rows';
import type { MarkerPayload } from '@/generated/api-types';
import { snapshot } from '../unit/continuation-fixtures';
import { show, skipOverflowFallback } from './support';

const wire = vi.hoisted(() => ({ byTurn: null as Record<string, EnvironmentChange[]> | null, access: null as WorkspaceAccess | null, rows: [] as EnvironmentChange[], observed: [] as string[], refuse: false, file: vi.fn() }));
skipOverflowFallback();
vi.mock('@/features/inspector/parts', async (original) => ({ ...await original<object>(), ThreadViewFrame: ({ children }: { children: (access: WorkspaceAccess) => ReactNode }) => wire.access === null ? null : children(wire.access) }));
vi.mock('@/features/files/FileTabs', async (original) => ({ ...await original<object>(), openFile: wire.file }));
vi.mock('@/api/workspace', async (original) => {
  const actual = await original<typeof Workspace>();
  return { ...actual, changesAccountQuery: (door: Workspace.Door, all: boolean, turnId?: string) => ({ ...actual.changesAccountQuery(door, all, turnId),
    queryFn: () => turnId !== undefined && wire.byTurn !== null ? Promise.resolve({ changes: wire.byTurn[turnId] ?? [], observed: [] }) : wire.refuse ? Promise.reject(new Error('the environment refuses its files')) : Promise.resolve({ changes: wire.rows, observed: wire.observed.filter((path) => !wire.rows.some((row) => row.path === path)) }) }) };
});
afterEach(async () => { cleanup(); vi.clearAllMocks(); wire.byTurn = null; await setLocale('en'); });

// One turn as the walk of a real long turn had it: a file created with 22 lines and then edited with nothing, one edited,
// and files a command wrote that no tool reported.
const created = fileChange('create', { turn: 'one', at: '2026-12-03T10:00:00Z', changes: [change('slugify.js', Array.from({ length: 22 }, (_, i) => `+line ${i}`).join('\n'), { change: 'add' })] });
const nothing = fileChange('empty-edit', { turn: 'one', at: '2026-12-03T10:01:00Z', changes: [change('slugify.js', '', { change: 'modify' })] });
const readme = fileChange('readme', { turn: 'one', at: '2026-12-03T10:02:00Z', changes: [change('README.md', '@@ -1 +1 @@\n-old\n+new\n')] });
const later = fileChange('later', { turn: 'two', at: '2026-12-03T11:00:00Z', changes: [change('later.ts', '@@ -1 +1 @@\n-a\n+b\n')] });
const items = new Map([created, nothing, readme, later].map((item) => [item.id, item]));
const order = [created.id, nothing.id, readme.id, later.id];
const OBSERVED = ['README.md', 'slugify.js', 'csvjoin.js', 'package.json'];
const entry = (item: typeof created): EnvironmentChange[] => item.kind === 'tool_call' && item.payload.tool.kind === 'file_change'
  ? item.payload.tool.changes.map((one) => ({ ...one, item_id: item.id, thread_id: 'thread', at: item.updated_at })) : [];
const account = { changes: [created, nothing, readme].flatMap(entry), observed: OBSERVED.filter((path) => !['README.md', 'slugify.js'].includes(path)) };

it('counts one number for one turn on every screen: the observed files, files a command wrote among them', () => {
  const observation = { observed: OBSERVED, complete: true };
  const card = turnChanges(items, order, 'one', { stream: 'main', ...observation });
  expect(card).toMatchObject({ coverage: 'observed' });
  expect(card.files).toHaveLength(4);
  const rows = accountRows(account.changes, account.observed);
  const work = describeWork(summarize([created, nothing, readme]), i18n.t, { count: card.files.length, coverage: card.coverage });
  expect(rows).toHaveLength(card.files.length);
  expect(changeTotals(account).files).toBe(card.files.length);
  expect(work).toContain(i18n.t('timeline.group.changed', { count: 4 }));
  expect(turnFilesLabel(i18n.t, card)).toBe(i18n.t('thread.turnFiles.changed', { count: 4 }));
});

it('gives a path the figures of its turn, drops an empty edit, and lists a command-written file as such', () => {
  const rows = accountRows(account.changes, account.observed);
  const slug = rows.find((row) => row.path === 'slugify.js');
  expect(slug).toMatchObject({ added: 22, removed: 0, byCommand: false });
  expect(slug?.entries).toHaveLength(2);
  expect(slug?.edits.map((one) => one.item_id)).toEqual(['create']);
  expect(rows.filter((row) => row.byCommand).map((row) => row.path)).toEqual(['csvjoin.js', 'package.json']);
  expect(accountTotals(rows)).toEqual({ files: 4, added: 23, removed: 1 });
  // Two real edits of one path sum, and are two edits.
  const twice = accountRows([...account.changes, ...entry(fileChange('again', { turn: 'one', at: '2026-12-03T10:03:00Z', changes: [change('README.md', '@@ -1 +1 @@\n-new\n+newer\n')] }))], []);
  expect(twice.find((row) => row.path === 'README.md')).toMatchObject({ added: 2, removed: 2 });
  expect(twice.find((row) => row.path === 'README.md')?.edits).toHaveLength(2);
});

it('says in the same words that a turn nobody observed is the tools’ count, and why a count is not whole', () => {
  const tools = turnChanges(items, order, 'two', { stream: 'main', observed: undefined });
  expect(tools).toMatchObject({ coverage: 'tools' });
  expect(turnFilesLabel(i18n.t, tools)).toBe(i18n.t('thread.turnFiles.reported', { count: 1 }));
  expect(workFilesLabel(i18n.t, tools.coverage, tools.files.length)).toBe(i18n.t('timeline.group.reported', { count: 1 }));
  expect(scopeCoverage([{ files_changed_paths: null }, { files_changed_paths: null }])).toBe('tools');
  expect(scopeCoverage([{ files_changed_paths: [] }, { files_changed_paths: ['a'], files_changed_complete: false }])).toBe('scoped');
  expect(scopeCoverage([{ files_changed_paths: [] }, { files_changed_paths: ['a'] }])).toBe('observed');
  const said = ['too_large', 'live_tree', 'off', 'timeout', 'not_ready', 'store_unavailable', 'indexing', null, 'folder_missing'].map((notice) => partialReason(i18n.t, notice));
  for (const words of said) expect(words).toContain(i18n.t('largeTree.recordingFileTools'));
  expect(new Set(said.slice(0, 6)).size).toBe(6);
  expect(said[8]).toContain(i18n.t('thread.turnFiles.reasons.folder_missing'));
});

function threadWith(turns: ReturnType<typeof turn>[], rows: typeof created[]) {
  const source = snapshot(), threadId = source.thread.id, read = captureThreadRead(threadId);
  const held = rows.map((item, index) => ({ ...item, thread_id: threadId, continuation_id: source.thread.id, seq_created: index + 1, seq_updated: index + 1 }));
  const opened = threadWriter.reset(threadId, { ...source, items: held, turns }, false, read);
  if (opened === null) throw new Error('The thread opens');
  return threadId;
}

it('counts the thread in the header button: the files of every turn, the lines of their totals, and a dash only where nothing changed', () => {
  const done = { ...turn('one', { ordinal: 1, state: 'completed', inputId: 'input' }), files_changed_paths: OBSERVED, files_changed_complete: true, files_added: 246, files_removed: 8 };
  const unobserved = turn('two', { ordinal: 2, state: 'completed', inputId: 'input-two' });
  // Only the end of the conversation is held: the turn's own totals and observed files are the turn's whole.
  const threadId = threadWith([done, unobserved], [later]);
  try {
    show(<ChangesButton threadId={threadId} onOpen={vi.fn()} />);
    const button = screen.getByRole('button');
    expect(button.getAttribute('aria-label')).toBe(`${i18n.t('thread.turnFiles.known', { count: 5 })} · ${i18n.t('thread.turnFiles.toolLines', { added: 247, removed: 9 })}`);
    expect(button).toHaveTextContent('5+247−9');
  } finally { threadWriter.evict(threadId); }
  cleanup();
  const empty = threadWith([turn('one', { ordinal: 1, state: 'completed', inputId: 'input' })], []);
  try {
    show(<ChangesButton threadId={empty} onOpen={vi.fn()} />);
    expect(screen.getByRole('button')).toHaveTextContent('–');
  } finally { threadWriter.evict(empty); }
});

it('says the turn’s whole figures from the totals the server wrote, whatever part of its rows is held', () => {
  const observation = { observed: OBSERVED, complete: true, lines: { added: 246, removed: 8 } };
  const card = turnChanges(new Map([[readme.id, readme]]), [readme.id], 'one', { stream: undefined, ...observation });
  expect(card).toMatchObject({ coverage: 'observed', added: 246, removed: 8 });
  expect(card.files).toHaveLength(4);
  // Where the turn has none (it was not observed), the rows held are summed as before.
  expect(turnChanges(new Map([[readme.id, readme]]), [readme.id], 'one', { observed: undefined })).toMatchObject({ coverage: 'tools', added: 1, removed: 1 });
});

function fixture() {
  const thread = snapshot(null).thread; const environment = thread.environment;
  if (environment === null) throw new Error('The panel needs its workspace');
  wire.access = { thread, environment, directory: thread.directory, door: { environmentId: environment.id, threadId: thread.id }, mayView: true, mayManage: true, mayWatchProcesses: true, mayShell: true };
  wire.rows = account.changes.map((row) => ({ ...row, thread_id: thread.id, at: AT })); wire.observed = OBSERVED;
  return wire.access;
}

it.each(['en', 'zh-CN'] as const)('lists the same four files in the Code panel, with summed figures and the command-written rows opening the file in %s', async (locale) => {
  await setLocale(locale); const access = fixture();
  show(<ChangesView tab={{ id: 'turn-changes', view: 'changes', of: { thread: access.thread.id, scope: 'thread' } }} area="main" />);
  const rows = await screen.findAllByTestId('change-row');
  expect(rows).toHaveLength(4);
  const slugify = rows.find((row) => within(row).queryByText('slugify.js') !== null);
  expect(slugify).toHaveTextContent('+22');
  expect(slugify).toHaveTextContent('−0');
  const commands = rows.filter((row) => row.hasAttribute('data-by-command'));
  expect(commands.map((row) => row.textContent)).toEqual([expect.stringContaining('csvjoin.js'), expect.stringContaining('package.json')]);
  for (const row of commands) expect(row).toHaveTextContent(i18n.t('inspector.changes.byCommand'));
  await userEvent.click(within(commands[0]!).getAllByRole('button')[0]!);
  expect(wire.file).toHaveBeenCalledExactlyOnceWith({ environmentId: access.environment.id, threadId: access.thread.id, path: 'csvjoin.js', permanent: false });
  expect(document.querySelector('[data-changes-count]')).toHaveTextContent(/4/u);
});

it('shows the entries of an opened path in order, an empty one not among them', async () => {
  const access = fixture();
  wire.rows = [...wire.rows, ...entry(fileChange('second', { turn: 'one', at: '2026-12-03T10:05:00Z', changes: [change('slugify.js', '@@ -1 +1 @@\n-line 0\n+line zero\n')] })).map((row) => ({ ...row, thread_id: access.thread.id }))];
  show(<ChangesView tab={{ id: 'turn-changes-open', view: 'changes', of: { thread: access.thread.id, scope: 'thread' } }} area="main" />);
  await screen.findAllByTestId('change-row');
  const slugify = screen.getAllByTestId('change-row').find((row) => within(row).queryByText('slugify.js') !== null)!;
  expect(slugify).toHaveTextContent(i18n.t('inspector.changes.edits', { count: 2 }));
  await userEvent.click(within(slugify).getAllByRole('button')[0]!);
  expect(within(slugify).getAllByTestId('change-edit')).toHaveLength(2);
});

it('counts what a sub-agent wrote in every figure of the turn, as the main agent’s edits are', () => {
  const own = fileChange('own-edit', { turn: 'one', changes: [change('d1.txt', '@@ -0,0 +1 @@\n+one\n', { change: 'add' })] });
  const child = { ...fileChange('child-edit', { turn: 'one', changes: [change('d2.txt', '@@ -0,0 +1 @@\n+two\n', { change: 'add' })] }), stream: 'sub-agent' };
  const threadId = threadWith([turn('one', { ordinal: 1, state: 'completed', inputId: 'input' })], [own, child]);
  try {
    const held = new Map([own, child].map((item) => [item.id, item]));
    expect(turnChanges(held, [own.id, child.id], 'one')).toMatchObject({ added: 2, removed: 0, files: [{ change: { path: 'd1.txt' } }, { change: { path: 'd2.txt' } }] });
    show(<ChangesButton threadId={threadId} onOpen={vi.fn()} />);
    expect(screen.getByRole('button')).toHaveAccessibleName(new RegExp(`^${i18n.t('thread.turnFiles.reported', { count: 2 })} · .*2`, 'u'));
    expect(screen.getByRole('button')).toHaveTextContent('2+2−0');
  } finally { threadWriter.evict(threadId); }
});

it('lists what a thread changed for whoever reads the thread, though the environment lets them read none of its files', async () => {
  const source = snapshot(), thread = source.thread, environment = thread.environment;
  if (environment === null) throw new Error('The panel needs its workspace');
  const access: WorkspaceAccess = { thread, environment, directory: thread.directory, door: { environmentId: environment.id, threadId: thread.id }, mayView: false, mayManage: false, mayWatchProcesses: false, mayShell: false };
  wire.access = access; wire.refuse = true;
  const done = { ...turn('one', { ordinal: 1, state: 'completed', inputId: 'input' }), files_changed_paths: OBSERVED, files_changed_complete: true };
  const held = [created, readme].map((item, index) => ({ ...item, thread_id: thread.id, continuation_id: thread.id, seq_created: index + 1, seq_updated: index + 1 }));
  threadWriter.reset(thread.id, { ...source, items: held, turns: [done] }, false, captureThreadRead(thread.id));
  try {
    show(<ChangesView tab={{ id: 'refused', view: 'changes', of: { scope: 'thread' } }} area="main" />);
    const rows = await screen.findAllByTestId('change-row');
    expect(rows).toHaveLength(4);
    expect(rows.filter((row) => row.hasAttribute('data-by-command'))).toHaveLength(2);
    expect(screen.queryByText(/can.t read files/iu)).not.toBeInTheDocument();
    await userEvent.click(within(rows.find((row) => within(row).queryByText('slugify.js') !== null)!).getAllByRole('button')[1]!);
    expect(await screen.findByRole('menuitem', { name: i18n.t('inspector.changes.openFile') })).toHaveAttribute('aria-disabled', 'true');
  } finally { wire.refuse = false; threadWriter.evict(thread.id); }
});

it('does not hold a turn chosen on another thread: the thread in front shows its own lists', async () => {
  const access = fixture();
  show(<ChangesView tab={{ id: 'other-turn', view: 'changes', of: { scope: 'turn', turn: 'older-turn', turnOf: 'another-thread' } }} area="main" />);
  await screen.findAllByTestId('change-row');
  expect(screen.getByRole('combobox', { name: i18n.t('thread.changeScopes.label') })).toHaveTextContent(i18n.t('thread.changeScopes.thread'));
  expect(screen.queryByText(i18n.t('thread.turnFiles.turnNumber', { number: 1 }))).not.toBeInTheDocument();
  expect(access.thread.id).not.toBe('another-thread');
});

it('has observed no turn without its own observation fields read as none', () => {
  expect(observationOf(undefined)).toEqual({ observed: undefined, complete: true });
});

/** Three turns of one run: a message, a turn that ended with work in the background, and two turns that work woke. */
function runWith() {
  const one = fileChange('r-one', { turn: 'r1', at: '2026-12-04T06:00:10Z', changes: [change('a.js', '@@ -0,0 +1 @@\n+a\n', { change: 'add' })] });
  const two = fileChange('r-two', { turn: 'r2', at: '2026-12-04T06:02:00Z', changes: [change('b.js', '@@ -0,0 +1 @@\n+b\n', { change: 'add' })] });
  const wakes = ['r2', 'r3'].map((id) => marker(`wake-${id}`, { marker: 'background_wake', data: { admitted: true, input_id: `in-${id}`, causes: [] } } as unknown as MarkerPayload, { turn: id }));
  const threadId = threadWith([turn('r1', { ordinal: 1, state: 'completed', inputId: 'in-r1' }), turn('r2', { ordinal: 2, state: 'completed', inputId: 'in-r2' }), turn('r3', { ordinal: 3, state: 'completed', inputId: 'in-r3' })],
    [one, wakes[0]!, two, wakes[1]!] as typeof created[]);
  const access = fixture();
  wire.byTurn = { r1: entry(one).map((row) => ({ ...row, thread_id: threadId })), r2: entry(two).map((row) => ({ ...row, thread_id: threadId })), r3: [] };
  return { threadId, access };
}

it('lists the files of every turn of the latest run under "This turn", though its last turn changed none', async () => {
  const { threadId, access } = runWith();
  try {
    show(<ChangesView tab={{ id: 'run-changes', view: 'changes', of: { scope: 'turn', turn: 'r3', turnOf: access.thread.id } }} area="main" />);
    const rows = await screen.findAllByTestId('change-row');
    expect(rows.map((row) => row.textContent)).toEqual([expect.stringContaining('b.js'), expect.stringContaining('a.js')]);
    expect(screen.getByRole('combobox', { name: i18n.t('thread.changeScopes.label') })).toHaveTextContent(i18n.t('thread.turnFiles.thisTurn'));
    expect(screen.queryByText(i18n.t('inspector.changes.none'))).not.toBeInTheDocument();
  } finally { threadWriter.evict(threadId); }
});

// The product's own files (the plan the agent proposed, a file a person attached) are not the thread's changes: no count names them.
const planFile = fileChange('plan-file', { turn: 'one', at: '2026-12-03T10:04:00Z', changes: [change('.orch/plans/plan-fizzy-tome.md', Array.from({ length: 25 }, (_, i) => `+step ${i}`).join('\n'), { change: 'add' })] });
const OWN = ['.orch/plans/plan-fizzy-tome.md', '.orch/attachments/red.png'];

it('leaves the product’s own files out of the turn’s files and lines, and of the Code panel’s rows', () => {
  const withPlan = new Map([...items, [planFile.id, planFile]]);
  const card = turnChanges(withPlan, [...order, planFile.id], 'one', { stream: undefined, observed: [...OBSERVED, ...OWN], complete: true, lines: { added: 246 + 25, removed: 8 } });
  expect(card.files).toHaveLength(4);
  expect(card.files.map((file) => file.change.path).filter((path) => path.startsWith('.orch'))).toEqual([]);
  expect(card).toMatchObject({ added: 246, removed: 8 });
  const rows = accountRows([...account.changes, ...entry(planFile)], [...account.observed, ...OWN]);
  expect(rows).toHaveLength(4);
  expect(accountTotals(rows)).toEqual({ files: 4, added: 23, removed: 1 });
  expect(rows.some((row) => row.path.startsWith('.orch'))).toBe(false);
  // A path that only lies under another folder named .orch is the work's own.
  expect(accountRows([], ['web/.orch/notes.md', '.orch_ignore']).map((row) => row.path)).toEqual(['.orch_ignore', 'web/.orch/notes.md']);
});

it('counts the same files in the header button and the Code panel with a plan file present', async () => {
  const done = { ...turn('one', { ordinal: 1, state: 'completed', inputId: 'input' }), files_changed_paths: [...OBSERVED, ...OWN], files_changed_complete: true, files_added: 246 + 25, files_removed: 8 };
  const threadId = threadWith([done], [created, readme, planFile]);
  try {
    show(<ChangesButton threadId={threadId} onOpen={vi.fn()} />);
    expect(screen.getByRole('button')).toHaveTextContent('4+246−8');
  } finally { threadWriter.evict(threadId); }
  cleanup();
  const access = fixture();
  wire.rows = [...wire.rows, ...entry(planFile).map((row) => ({ ...row, thread_id: access.thread.id, at: AT }))]; wire.observed = [...OBSERVED, ...OWN];
  show(<ChangesView tab={{ id: 'turn-changes', view: 'changes', of: { thread: access.thread.id, scope: 'thread' } }} area="main" />);
  expect(await screen.findAllByTestId('change-row')).toHaveLength(4);
  expect(document.querySelector('[data-changes-count]')).toHaveTextContent(/4/u);
});
