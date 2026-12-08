/** The files this thread's turns changed, newest first, each opening as a difference; or those of every thread in its environment.
 *
 * What the agent did to the files, read from the file changes of the tool calls: each file once, with
 * what was added and removed, when, and by which thread. A row opens its latest difference beneath it; its
 * menu opens the difference or the file as a tab, copies the path, and puts the difference into the
 * message. A switch adds the changes of every other thread that works in the same environment. The list
 * is read again a moment after the conversation moves, since it is made of what the conversation does.
 */
import { useNoFilesReason } from '@/features/files/machineDoors';
import { useQueries, useQuery, useQueryClient } from '@tanstack/react-query';
import { ChevronRight, CircleHelp, FileDiff, FileMinus, FilePen, FilePlus, FileSymlink, Link2, MessageSquarePlus, MoreHorizontal, ExternalLink } from 'lucide-react';
import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { changesAccountQuery, gitStatusQuery, type ChangesAccount, type Door } from '@/api/workspace';
import { addToMessage } from '@/features/files/AddToMessage';
import { openDifference, openFile } from '@/features/files/FileTabs';
import { workspaceDenial, type WorkspaceAccess } from '@/features/files/door';
import type { EnvironmentChange, Item, Turn } from '@/generated/api-types';
import type { ViewProps } from '@/features/workbench/views';
import { useDebounced } from '@/lib/debounce';
import { cx } from '@/ui/cx';
import type { DiffLayout } from '@/ui/DiffView';
import { EmptyState } from '@/ui/EmptyState';
import { ErrorState } from '@/ui/ErrorState';
import { Menu, type MenuEntry } from '@/ui/Menu';
import { RelativeTime } from '@/ui/RelativeTime';
import { SkeletonRows } from '@/ui/Skeleton';
import { Switch } from '@/ui/Switch';
import { copyText } from '@/ui/clipboard';
import { UndoChange, undoUnavailable } from '@/features/timeline/UndoChange';
import { holds } from '@/lib/permissions';
import { useShallow } from 'zustand/react/shallow';
import { useThreadPart } from '@/realtime/stores/thread';
import { buildRuns, runTurnIds } from '@/features/timeline/runs';
import { setPanelScope } from '@/features/workbench/panelScope';
import { contentTarget } from '@/features/workbench/contentAddress';
import { findTab } from '@/features/workbench/layout';
import { Button } from '@/ui/Button';
import { describeStep } from '@/features/timeline/titles';
import { anyUnrecorded, filesCountLabel, noticeWords, partialReason, recordingNoticeOf, scopeCoverage } from '@/features/timeline/turnChanges';
import { formatNumber } from '@/lib/format';
import { useFormatContext } from '@/lib/appearance';
import { accountRows, accountTotals, type AccountRow } from './changesAccount';
import { Select } from '@/ui/Select';
import { Tooltip } from '@/ui/Tooltip';
import { IconButton } from '@/ui/IconButton';
import { GitPanel } from './Git';
import { useViewShown } from '@/features/workbench/viewOpening';
import { useTabName, useWorkbench } from '@/features/workbench/store';
import { useErrorText } from '@/ui/errorText';
import { ReviewableDiff } from '@/features/source/Review';

import { PathLabel, ThreadViewFrame } from './parts';

const ICONS = { add: FilePlus, modify: FilePen, delete: FileMinus, rename: FileSymlink } as const;

/** How long after the conversation moves the list is read again: the agent writes in bursts. */
const REFRESH_AFTER_MS = 1_000;

/** Asks for the changes again when the conversation moves, and now and then in any case. */
export function useChangesRefresh(door: Door, seq: number, shown = true): void {
  const client = useQueryClient();
  const settled = useDebounced(seq, REFRESH_AFTER_MS);
  useEffect(() => {
    if (!shown) return;
    void client.invalidateQueries({ queryKey: ['workspace-changes', door.environmentId] });
  }, [settled, client, door.environmentId, shown]);
}

function ChangeRow({ row, access, open, onToggle, layout, onLayout }: { row: AccountRow & { latest: EnvironmentChange }; access: WorkspaceAccess; open: boolean; onToggle: () => void; layout: DiffLayout; onLayout: (layout: DiffLayout) => void }) {
  const { t } = useTranslation();
  const change = row.latest;
  const [undoing, setUndoing] = useState(false);
  const Icon = ICONS[change.change];
  const own = change.thread_id === access.thread.id;
  const noFiles = useNoFilesReason(access.door.environmentId, access.mayManage);
  const undoRefusal = !access.mayManage ? t('files.permission.manage') : noFiles ?? undoUnavailable(change);
  const entries = (): MenuEntry[] => [
    {
      id: 'diff',
      label: t('inspector.changes.openDifference'),
      icon: <FileDiff aria-hidden />,
      onSelect: () => openDifference({ kind: 'change', environmentId: access.door.environmentId, threadId: access.thread.id, path: change.path, item: change.item_id }),
    },
    {
      id: 'file',
      label: t('inspector.changes.openFile'),
      icon: <ExternalLink aria-hidden />,
      disabled: !access.mayView ? workspaceDenial(t, 'files.view', access.environment) : change.change === 'delete' ? t('inspector.changes.deleted') : false,
      onSelect: () => openFile({ environmentId: access.door.environmentId, threadId: access.thread.id, path: change.path, permanent: false }),
    },
    { id: 'sep', type: 'separator' },
    { id: 'copy', label: t('files.menu.copyPath'), icon: <Link2 aria-hidden />, onSelect: () => void copyText(change.path) },
    { id: 'copy-patch', label: t('timeline.step.copyPatch'), icon: <FileDiff aria-hidden />, disabled: change.diff === null ? t('inspector.changes.noDifference') : false, onSelect: () => { if (change.diff !== null) void copyText(change.diff); } },
    {
      id: 'add',
      label: t('files.addToMessage'),
      icon: <MessageSquarePlus aria-hidden />,
      disabled: !holds(access.thread.access, 'thread.interact') ? t('composer.row.readOnly') : change.diff === null ? t('inspector.changes.noDifference') : false,
      onSelect: () => addToMessage(access.thread.id, { kind: 'difference', path: change.path, text: change.diff ?? '' }),
    },
    { id: 'undo', label: t('thread.undo.action'), disabled: undoRefusal === null ? false : undoRefusal === 'structural' ? t('thread.undo.structural') : undoRefusal === 'incomplete' ? t('thread.undo.incomplete') : undoRefusal,
      onSelect: () => setUndoing(true) },
  ];
  return (
    <li className="border-b border-border last:border-b-0" data-testid="change-row">
      <div className="group/row flex items-center gap-1 pr-1">
        <button
          type="button"
          aria-expanded={open}
          onClick={onToggle}
          className="focus-inset flex min-h-(--row-height) min-w-0 flex-1 items-center gap-2 px-2 text-left text-base hover:bg-bg-muted"
        >
          <ChevronRight className={cx('shrink-0 text-text-subtle transition-transform', open && 'rotate-90')} aria-hidden />
          <Icon className="shrink-0 text-text-muted" aria-hidden />
          <PathLabel path={change.path} />
          {!change.binary && (
            <span className="shrink-0 text-xs tabular-nums">
              {row.edits.length > 1 && <span className="mr-1 text-text-muted">{t('inspector.changes.edits', { count: row.edits.length })}</span>}
              <span className="text-success-text">{`+${row.added}`}</span> <span className="text-danger-text">{`−${row.removed}`}</span>
            </span>
          )}
        </button>
        <Menu
          label={t('inspector.changes.menuFor', { path: change.path })}
          trigger={
            <button
              type="button"
              aria-label={t('inspector.changes.menuFor', { path: change.path })}
              className="focus-inset inline-flex size-(--control-sm) shrink-0 items-center justify-center rounded-md text-text-muted hover:bg-border hover:text-text"
            >
              <MoreHorizontal aria-hidden />
            </button>
          }
          entries={entries()}
        />
      </div>
      <p className="px-3 pb-1 text-xs text-text-muted">
        {own ? t('inspector.changes.byThis') : t('inspector.changes.byOther')}{' '}<RelativeTime at={change.at} />
      </p>
      {open && (
        <div className="flex flex-col gap-2 px-2 pb-2">
          {(row.edits.length === 0 ? row.entries.slice(-1) : row.edits).map((entry, index) => (
            <EditEntry key={`${entry.item_id}.${index}`} entry={entry} number={index + 1} named={row.edits.length > 1} access={access} layout={layout} onLayout={onLayout} />
          ))}
        </div>
      )}
      {undoing && <UndoChange change={change} access={access} onClose={() => setUndoing(false)} />}
    </li>
  );
}

/** One edit of a path, under the name of the step that made it. */
function EditEntry({ entry, number, named, access, layout, onLayout }: { entry: EnvironmentChange; number: number; named: boolean; access: WorkspaceAccess; layout: DiffLayout; onLayout: (layout: DiffLayout) => void }) {
  const { t } = useTranslation();
  const item = useThreadPart(access.thread.id, (view) => entry.thread_id === access.thread.id ? view.items.get(entry.item_id) : undefined);
  const step = item?.kind === 'tool_call' ? describeStep(item, t).text : t('inspector.changes.edit', { number });
  return <div data-testid="change-edit">
    {named && <p className="pb-1 text-xs text-text-muted">{step}</p>}
    <ReviewableDiff
      threadId={access.thread.id}
      path={entry.path}
      itemId={entry.thread_id === access.thread.id ? entry.item_id : null}
      diff={entry.diff}
      change={entry.change}
      binary={entry.binary}
      truncated={entry.truncated}
      layout={layout}
      onLayout={onLayout}
      label={t('files.difference.label', { name: entry.path })}
    />
  </div>;
}

/** A file the turns observed changed and no tool reported: written by a command, so it has no difference; the row opens the file as it is now. */
function CommandRow({ row, access }: { row: AccountRow; access: WorkspaceAccess }) {
  const { t } = useTranslation();
  const open = () => openFile({ environmentId: access.door.environmentId, threadId: access.thread.id, path: row.path, permanent: false });
  return (
    <li className="border-b border-border last:border-b-0" data-testid="change-row" data-by-command>
      <div className="group/row flex items-center gap-1 pr-1">
        <button type="button" onClick={open} className="focus-inset flex min-h-(--row-height) min-w-0 flex-1 items-center gap-2 px-2 text-left text-base hover:bg-bg-muted">
          <ChevronRight className="invisible shrink-0" aria-hidden />
          <FilePen className="shrink-0 text-text-muted" aria-hidden />
          <PathLabel path={row.path} />
        </button>
        <Menu
          label={t('inspector.changes.menuFor', { path: row.path })}
          trigger={
            <button type="button" aria-label={t('inspector.changes.menuFor', { path: row.path })}
              className="focus-inset inline-flex size-(--control-sm) shrink-0 items-center justify-center rounded-md text-text-muted hover:bg-border hover:text-text">
              <MoreHorizontal aria-hidden />
            </button>
          }
          entries={[
            { id: 'file', label: t('inspector.changes.openFile'), icon: <ExternalLink aria-hidden />, onSelect: open },
            { id: 'sep', type: 'separator' },
            { id: 'copy', label: t('files.menu.copyPath'), icon: <Link2 aria-hidden />, onSelect: () => void copyText(row.path) },
          ]}
        />
      </div>
      <p className="px-3 pb-1 text-xs text-text-muted">{t('inspector.changes.byCommand')}</p>
    </li>
  );
}

/** What a thread's own rows say it changed: every edit its tool calls reported, and the files its turns observed that no tool did. */
function threadAccount(items: ReadonlyMap<string, Item>, turns: ReadonlyMap<string, Turn>, threadId: string, turnIds: readonly string[] | undefined): ChangesAccount {
  const changes: EnvironmentChange[] = [];
  for (const item of items.values()) {
    if (item.kind !== 'tool_call' || item.payload.tool.kind !== 'file_change' || turnIds !== undefined && (item.turn_id === null || !turnIds.includes(item.turn_id))) continue;
    for (const one of item.payload.tool.changes) changes.push({ ...one, item_id: item.id, thread_id: threadId, at: item.updated_at });
  }
  changes.sort((one, other) => Date.parse(one.at) - Date.parse(other.at));
  const reported = new Set(changes.map((one) => one.path));
  const observed = [...new Set([...turns.values()].filter((turn) => turnIds === undefined || turnIds.includes(turn.id)).flatMap((turn) => turn.files_changed_paths ?? []))].filter((path) => !reported.has(path));
  return { changes, observed };
}

/** An older turn or one the person chose is named by its number, as the sticky prompt names it; the front thread's latest is "This turn". */
function TurnName({ threadId, turnId }: { threadId: string; turnId: string }) {
  const { t } = useTranslation();
  const ordinal = useThreadPart(threadId, (view) => view.turns.get(turnId)?.ordinal);
  return <>{t('thread.turnFiles.turnNumber', { number: ordinal ?? '…' })}</>;
}

/** One read of a run's changes: what each of its turns changed, put together. */
function joinAccounts(accounts: readonly ChangesAccount[]): ChangesAccount {
  const [only] = accounts;
  if (only !== undefined && accounts.length === 1) return only;
  const changes = accounts.flatMap((account) => account.changes).sort((one, other) => Date.parse(one.at) - Date.parse(other.at));
  return { changes, observed: [...new Set(accounts.flatMap((account) => account.observed))] };
}

/** `turnIds`: the turns of one run, whose changes are read together (the heading names the run by its first turn). */
function RecordedChanges({ access, turnIds, latest }: { access: WorkspaceAccess; turnIds?: readonly string[]; latest?: boolean }) {
  const { t } = useTranslation();
  const { locale } = useFormatContext();
  const shown = useViewShown();
  const [all, setAll] = useState(false);
  const [open, setOpen] = useState<string | null>(null);
  const [layout, setLayout] = useState<DiffLayout>('one');
  const turnId = turnIds?.[0];
  const reads = useQueries({ queries: (turnIds ?? [undefined]).map((id) => ({ ...changesAccountQuery(access.door, id === undefined && all, id), enabled: shown })) });
  const joined = reads.every((read) => read.data !== undefined) ? joinAccounts(reads.map((read) => read.data)) : undefined;
  const query = { data: joined, error: reads.find((read) => read.error !== null)?.error ?? null, refetch: () => Promise.all(reads.map((read) => read.refetch())),
    failureReason: reads.find((read) => read.failureReason !== null)?.failureReason ?? null, isFetching: reads.some((read) => read.isFetching) };
  useChangesRefresh(access.door, access.thread.seq, shown);
  // Who reads a thread reads what it changed: where the environment does not let them read its files, the list is the thread's own,
  // from its tool calls and the files its turns observed; only opening a file as it is now asks the environment.
  const heldItems = useThreadPart(access.thread.id, (view) => view.items);
  const heldTurns = useThreadPart(access.thread.id, (view) => view.turns);
  const refused = query.error !== null && query.data === undefined;
  const account = useMemo(() => query.data ?? (refused ? threadAccount(heldItems, heldTurns, access.thread.id, turnIds) : undefined), [query.data, refused, heldItems, heldTurns, access.thread.id, turnIds]);
  const rows = useMemo(() => account === undefined ? undefined : accountRows(account.changes, account.observed), [account]);
  const totals = rows === undefined ? null : accountTotals(rows);
  // How the turns of this scope were observed decides the words of the count, as on the turn's own card.
  const coverage = useThreadPart(access.thread.id, (view) => scopeCoverage(turnIds === undefined ? view.turns.values() : turnIds.map((id) => view.turns.get(id)).filter((held) => held !== undefined)));
  const notice = useThreadPart(access.thread.id, (view) => recordingNoticeOf(view.turns.values()));
  const unrecorded = useThreadPart(access.thread.id, (view) => anyUnrecorded(turnIds === undefined ? view.turns.values() : turnIds.map((id) => view.turns.get(id)).filter((held) => held !== undefined)));
  const reason = coverage === 'observed' ? '' : partialReason(t, notice);
  return (
    <div className="flex h-full min-h-0 flex-col" data-testid="changes-panel">
      <div className="flex min-w-0 flex-wrap items-center justify-between gap-x-3 gap-y-1 border-b border-border px-3 py-2">
        {turnId === undefined ? <Switch label={t('inspector.changes.all')} tooltip={t('inspector.changes.allAbout')} checked={all} onCheckedChange={setAll} /> : <span className="text-sm text-text-muted">{latest === false ? <TurnName threadId={access.thread.id} turnId={turnId} /> : t('thread.turnFiles.thisTurn')}</span>}
        {totals !== null && totals.files > 0 && <Tooltip content={reason}>
          <span className="text-xs text-text-muted tabular-nums" data-changes-count>
            {filesCountLabel(t, coverage, totals.files)}{(totals.added > 0 || totals.removed > 0) && <> · <span className="text-success-text">{`+${formatNumber(totals.added, locale)}`}</span> <span className="text-danger-text">{`−${formatNumber(totals.removed, locale)}`}</span></>}
          </span>
        </Tooltip>}
      </div>
      {query.error !== null && account === undefined ? (
        <ErrorState compact className="flex-1" error={query.error} onRetry={() => void query.refetch()} />
      ) : rows === undefined ? (
        <SkeletonRows reads={reads} rows={4} />
      ) : rows.length === 0 ? (
        unrecorded && !all ? <EmptyState compact className="flex-1" icon={<FileDiff aria-hidden />} title={t('inspector.changes.notRecorded')} description={noticeWords(t, notice)} />
          : <EmptyState compact className="flex-1" icon={<FileDiff aria-hidden />} title={all ? t('inspector.changes.noneAll') : t('inspector.changes.none')} description={t('inspector.changes.noneAbout')} />
      ) : (
        <ul className="min-h-0 flex-1 overflow-auto" aria-label={t('inspector.changes.list')}>
          {rows.map((row) => row.latest === null ? <CommandRow key={`command.${row.path}`} row={row} access={access} />
            : <ChangeRow key={`path.${row.path}`} row={{ ...row, latest: row.latest }} access={access} open={open === row.path} onToggle={() => setOpen(open === row.path ? null : row.path)} layout={layout} onLayout={setLayout} />)}
        </ul>
      )}
    </div>
  );
}

type ChangeScope = 'turn' | 'thread' | 'git';

function ChangesPanel({ tabId, scoped, access, turnId, turnOf, initialScope }: { tabId: string; scoped: boolean; access: WorkspaceAccess; turnId?: string; turnOf?: string; initialScope?: ChangeScope }) {
  const { t } = useTranslation();
  const explain = useErrorText();
  const shown = useViewShown();
  const [scope, setScope] = useState<ChangeScope>(initialScope ?? (turnId === undefined ? 'thread' : 'turn'));
  const [checkRepository, setCheckRepository] = useState(initialScope === 'git');
  const turns = useThreadPart(access.thread.id, (view) => view.turns);
  const latest = [...turns.values()].reduce<{ ordinal: number; id: string } | null>((held, turn) => held === null || turn.ordinal > held.ordinal ? turn : held, null);
  // A turn chosen with Review holds for the thread it was chosen on; with another thread in front, that thread's latest turn is the one.
  const chosen = turnId !== undefined && (turnOf ?? access.thread.id) === access.thread.id ? turnId : undefined;
  const newest = access.thread.current_turn_id ?? latest?.id;
  const selectedTurn = chosen ?? newest;
  // The latest run is "This turn": the turn somebody started and every turn its background work woke; an older one is named by its first turn.
  const run = useThreadPart(access.thread.id, useShallow((view) => selectedTurn === undefined ? [] : runTurnIds(buildRuns(view), selectedTurn)));
  const current = selectedTurn === undefined || newest === undefined || run.includes(newest);
  const headTurn = run[0] ?? selectedTurn;
  // Fixed on a thread that is not the one in front: the head says so and follows the front again in one act.
  const front = useWorkbench((state) => { const page = state.activeContent === null ? null : findTab(state.layout, state.activeContent)?.tab; const target = page === null || page === undefined ? null : contentTarget(page); return target?.kind === 'thread' ? target.id : null; });
  const elsewhere = scoped && front !== null && front !== access.thread.id;
  // The tab says which thread it is of, and which turn where one was chosen, never a number of views.
  useTabName(tabId, [t('views.changes.title'), access.thread.name, ...(chosen === undefined || current ? [] : [t('thread.turnFiles.turnNumber', { number: turns.get(headTurn ?? chosen)?.ordinal ?? '…' })])].join(' · '), FileDiff);
  // This report belongs to the visible scope control and is shared with the ordinary Git panel.
  const git = useQuery({ ...gitStatusQuery(access.door), enabled: shown && checkRepository, staleTime: Infinity, refetchOnWindowFocus: false, refetchOnReconnect: false, retry: false });
  const repository = git.data?.available === true;
  const gitReason = git.error !== null ? explain(git.error).message : git.data?.available === false ? git.data.reason === 'git_missing' ? t('inspector.git.missing')
    : git.data.reason === 'offline' ? t('inspector.git.offline') : t('inspector.git.needsRepository')
    : t(checkRepository ? 'thread.changeScopes.repositoryUnknown' : 'thread.changeScopes.checkRepository');
  const shownScope = scope === 'git' && !repository || scope === 'turn' && selectedTurn === undefined ? 'thread' : scope;
  return <div className="flex h-full min-h-0 flex-col">
    <div className="flex min-w-0 flex-wrap items-center gap-2 border-b border-border px-3 py-2" onFocusCapture={() => setCheckRepository(true)} onPointerDownCapture={() => setCheckRepository(true)}>
      <Select label={t('thread.changeScopes.label')} hideLabel value={shownScope} onValueChange={(value) => {
        if (value === 'thread' || value === 'turn' && selectedTurn !== undefined || value === 'git' && repository) setScope(value);
      }} options={[
        { value: 'turn', label: selectedTurn === undefined || current ? t('thread.turnFiles.thisTurn') : t('thread.turnFiles.turnNumber', { number: turns.get(headTurn ?? selectedTurn)?.ordinal ?? '…' }), disabled: selectedTurn === undefined, description: selectedTurn === undefined ? t('thread.changeScopes.chooseTurn') : undefined },
        { value: 'thread', label: t('thread.changeScopes.thread') },
        ...(repository ? [{ value: 'git', label: t('thread.changeScopes.git') }] : []),
      ]} />
      {elsewhere && <span className="flex min-w-0 items-center gap-2 text-sm text-text-muted" data-changes-elsewhere><span className="min-w-0 truncate">{t('inspector.changes.elsewhere', { name: access.thread.name })}</span>
        <Button size="sm" variant="ghost" onClick={() => setPanelScope(tabId, { mode: 'follow' })}>{t('inspector.changes.followFront')}</Button></span>}
      {!repository && <Tooltip content={gitReason}><span role="img" tabIndex={0} className="rounded-sm text-text-subtle" aria-label={gitReason}><CircleHelp aria-hidden className="size-4" /></span></Tooltip>}
      {checkRepository && !repository && <IconButton size="sm" action="refresh" label={t('inspector.git.refresh')} pending={git.isFetching} onClick={() => void git.refetch()} />}
    </div>
    <div className="min-h-0 flex-1">{shownScope === 'git' ? <GitPanel access={access} />
      : <RecordedChanges key={`${shownScope}:${run.join('|')}`} access={access} {...(shownScope === 'turn' && selectedTurn !== undefined ? { turnIds: run, latest: current } : {})} />}</div>
  </div>;
}

/** The Changes view of a thread. */
export function ChangesView({ tab }: ViewProps) {
  const turnId = tab.of?.turn;
  const turnOf = tab.of?.turnOf;
  const initialScope = tab.of?.scope === 'thread' || tab.of?.scope === 'turn' || tab.of?.scope === 'git' ? tab.of.scope : undefined;
  return <ThreadViewFrame need="thread.view" icon={<FileDiff aria-hidden />}>{(access) => <ChangesPanel key={`${access.thread.id}:${access.door.environmentId}:${initialScope ?? ''}:${turnId ?? ''}`} tabId={tab.id} scoped={tab.scope?.mode === 'fixed'} access={access}
    {...(turnId === undefined ? {} : { turnId })} {...(turnOf === undefined ? {} : { turnOf })} {...(initialScope === undefined ? {} : { initialScope })} />}</ThreadViewFrame>;
}
