/** A lazily read tree grid: safe paths, aligned optional columns, a sticky header and the tree's keyboard. */
import { AsAdminMark } from '@/ui/AsAdminMark';
import { PathLink } from '@/shell/TrailLink';
import { linkTo } from '@/lib/links';
import { ContainedThreadStateIcon, ThreadStateIcon } from '@/ui/ThreadState';
import { defaultRangeExtractor, useVirtualizer } from '@tanstack/react-virtual';
import { ArrowDown, ArrowUp, Bot, Box, Boxes, ChevronDown, ChevronRight, Copy, Filter, FolderTree, GraduationCap, HardDrive, Layers3, LayoutTemplate, LockKeyhole, MessageSquare, MoreHorizontal, Plug, PlugZap, Server } from 'lucide-react';
import { createContext, Fragment, type CSSProperties, type KeyboardEvent, memo, type ReactNode, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { ApiError } from '@/api/client';
import { type EverythingFilter } from '@/api/everything';
import { openAccess } from '@/features/access/AccessDialog';
import { COLUMN_SORT, DEFAULT_COLUMNS, type Column } from '@/features/everything/columns';
import { groupedRecents, recentAt, recentGroup } from '@/features/navigation/recent';
import { showInTree } from '@/features/navigation/showInTree';
import { useAppearance } from '@/lib/appearance';
import { useNow } from '@/lib/time';
import type { EverythingRow, UserRef } from '@/generated/api-types';
import { Button } from '@/ui/Button';
import { ByteSize } from '@/ui/ByteSize';
import { ContextMenu } from '@/ui/ContextMenu';
import { ErrorAlert } from '@/ui/ErrorState';
import { IconButton } from '@/ui/IconButton';
import { Menu, type MenuEntry } from '@/ui/Menu';
import { NodeIcon } from '@/ui/NodeIcon';
import { RelativeTime } from '@/ui/RelativeTime';
import { nearestPlace, RowPath, RowPlace } from '@/ui/RowDetails';
import { isWorkState, StateIcon } from '@/ui/StateChip';
import { SkeletonRows } from '@/ui/Skeleton';
import { UserChip } from '@/ui/UserChip';
import { Checkbox } from '@/ui/Checkbox';
import { copyText } from '@/ui/clipboard';
import { Tooltip } from '@/ui/Tooltip';
import { BranchReader } from './BranchReader';
import { isItem, keyOf, visibleRows, type Branch, type Entry, type Item as VisibleItem } from './rows';
import './everything-rows.css';

/** Desktop cells share the row-height token; narrow rows grow to show their labelled details. */
const CELL = 'min-w-0 px-3 py-2 text-start align-middle text-sm wrap-anywhere text-text-muted group-data-[wide]/inventory:h-(--table-row-height) group-data-[wide]/inventory:border-b group-data-[wide]/inventory:border-border group-data-[wide]/inventory:py-1 group-data-[wide]/inventory:wrap-normal group-data-[wide]/inventory:whitespace-nowrap';
const ICON_CLASS = 'size-4 shrink-0 text-text-subtle';
// Five rem holds Where and its sort arrow; extra columns widen the table, not their text.
const PLACE_MIN_REM = 5;
const ACTION_REM = 2.5;
const CHOICE_REM = 2;
const COLUMN_REM: Record<Exclude<Column, 'name' | 'where'>, number> = {
  kind: 7, owner: 10, created: 7.5, created_by: 10, last_activity: 7.5,
  state: 5, size: 7, my_access: 8, tags: 12, opened: 7.5, activity_by: 7.5,
};
const RESOURCE_ICONS = new Map<string, ReactNode>(Object.entries({
  environment: <Boxes className={ICON_CLASS} aria-hidden />,
  provider: <PlugZap className={ICON_CLASS} aria-hidden />,
  agent: <Bot className={ICON_CLASS} aria-hidden />,
  mcp_server: <Plug className={ICON_CLASS} aria-hidden />,
  host: <Server className={ICON_CLASS} aria-hidden />,
  machine: <Server className={ICON_CLASS} aria-hidden />,
  mount: <HardDrive className={ICON_CLASS} aria-hidden />,
  template: <LayoutTemplate className={ICON_CLASS} aria-hidden />,
  pool: <Layers3 className={ICON_CLASS} aria-hidden />,
  skill: <GraduationCap className={ICON_CLASS} aria-hidden />,
  chat: <MessageSquare className={ICON_CLASS} aria-hidden />,
  group: <FolderTree className={ICON_CLASS} aria-hidden />,
}));

interface TreeState {
  extraColumns: readonly Column[];
  selection?: EverythingSelection | undefined;
  rows: readonly VisibleItem[];
  jump: (position: string) => void;
  reader: string;
  columns: readonly Column[];
  filter: EverythingFilter;
  all: boolean;
  closed: ReadonlySet<string>;
  opened: ReadonlySet<string>;
  toggle: (key: string, open: boolean) => void;
  active: string | null;
  focus: (key: string) => void;
  onOwner?: ((owner: UserRef) => void) | undefined;
}
const Tree = createContext<TreeState | null>(null);
function useTree(): TreeState {
  const tree = useContext(Tree);
  if (tree === null) throw new Error('The table needs its tree state.');
  return tree;
}

export interface EverythingSelection {
  selected: ReadonlySet<string>;
  toggle: (row: EverythingRow, selected: boolean) => void;
  all: (rows: readonly EverythingRow[]) => void;
  clear: () => void;
}

/** Listing selection serves the same Share act as its rows; the dialog rechecks every page. */
export function shareableRow(row: EverythingRow): boolean {
  return row.my_access !== 'path_only' && row.can_share && row.kind !== 'group' && row.kind !== 'machine' && row.kind !== 'chat';
}

/** Flat rows with a State column keep identity and activity in separate first-line slots. */
export function KindIcon({ row, activity = true }: { row: { id: string; kind: string; path: EverythingRow['path']; thread_display?: EverythingRow['thread_display'] }; activity?: boolean }) {
  const kind = row.kind;
  if (kind === 'thread' && activity) return <ThreadStateIcon display={row.thread_display ?? null} />;
  if (kind === 'org' || kind === 'project' || kind === 'topic' || kind === 'thread' || kind === 'document') {
    const parent = row.path.filter((step) => step.id !== row.id).at(-1);
    return <NodeIcon kind={kind === 'project' && parent?.kind === 'project' ? 'folder' : kind} />;
  }
  return RESOURCE_ICONS.get(kind) ?? <Box className={ICON_CLASS} aria-hidden />;
}

function Cell({ column, row, onOwner }: { column: Column; row: EverythingRow; onOwner: TreeState['onOwner'] }): ReactNode {
  const { t } = useTranslation();
  if (row.kind === 'group' || (row.my_access === 'path_only' && column !== 'kind' && column !== 'my_access')) return null;
  switch (column) {
    case 'name': return null;
    case 'kind': return t(`everything.kinds.${row.kind}`, { defaultValue: t('everything.unknownKind') });
    case 'owner': return row.owner === null ? '—' : <span className="inline-flex items-center gap-1"><UserChip user={row.owner} thing={{ kind: row.kind, id: row.id }} />{onOwner !== undefined && <IconButton size="sm" label={t('everything.onlyOwner', { name: row.owner.display_name })} icon={<Filter aria-hidden />} onClick={() => row.owner !== null && onOwner(row.owner)} />}</span>;
    case 'created_by': return row.created_by === null ? '—' : <UserChip user={row.created_by} thing={{ kind: row.kind, id: row.id }} />;
    case 'activity_by': return row.activity_by === undefined || row.activity_by === null ? '—' : <UserChip className="max-w-full" user={row.activity_by} thing={{ kind: row.kind, id: row.id }} />;
    case 'where': return row.place_label === null ? '—' : <RowPath path={row.place_label} />;
    case 'opened': return row.last_opened === undefined || row.last_opened === null ? '—' : <RelativeTime compact at={row.last_opened} />;
    case 'created': return row.created_at === null ? '—' : <RelativeTime at={row.created_at} />;
    case 'last_activity': return row.last_activity === null ? '—' : <RelativeTime at={row.last_activity} />;
    case 'state': return row.kind === 'thread'
      ? row.thread_display === null || row.thread_display === undefined ? '—' : t(`state.${row.thread_display.state}`)
      : row.state === null ? '—' : t(`everything.states.${row.state}`, { defaultValue: t('everything.unknown') });
    case 'my_access': return t(`everything.access.${row.my_access}`);
    case 'tags': return row.tags.length === 0 ? '—' : <span className="flex flex-wrap gap-1">{row.tags.map((tag) => <span key={tag.id} className="rounded-sm bg-bg-muted px-1">{tag.name}</span>)}</span>;
    case 'size': return <span className="flex flex-col gap-1">{row.size_bytes === null ? '—' : <ByteSize bytes={row.size_bytes} />}{row.takes !== null && <span className="text-xs">{[
      row.takes.cpus === null ? null : t('everything.cpus', { count: row.takes.cpus }),
      row.takes.memory_bytes === null ? null : <span key="memory">{t('everything.memory')} <ByteSize bytes={row.takes.memory_bytes} /></span>,
      row.takes.storage_bytes === null ? null : <span key="storage">{t('everything.storage')} <ByteSize bytes={row.takes.storage_bytes} /></span>,
    ].filter((one) => one !== null).map((one, index) => <Fragment key={index}>{index === 0 ? null : ' · '}{one}</Fragment>)}</span>}</span>;
  }
}

function RecordedTime({ column, row }: { column: 'opened' | 'created' | 'last_activity'; row: EverythingRow }) {
  const at = (column === 'opened' ? row.last_opened : column === 'created' ? row.created_at : row.last_activity) ?? null;
  return at === null ? '—' : <RelativeTime compact at={at} />;
}

const Row = memo(function Row({ row, parentKey, parentPosition, position, depth, first, stale = false, index, measure }: {
  row: EverythingRow; parentKey: string | null; parentPosition: string | null; position: string; depth: number; first: boolean; stale?: boolean;
  index: number; measure?: ((element: HTMLTableRowElement | null) => void) | undefined;
}) {
  const { t } = useTranslation();
  const tree = useTree();
  const key = keyOf(row);
  const recent = tree.filter.recent;
  const flat = recent !== undefined;
  const timeColumn = recent === 'opened' ? 'opened' : 'last_activity';
  const place = nearestPlace(row);
  const actor = row.activity_by ?? null;
  const state = row.kind === 'thread'
    ? row.my_access === 'path_only' || row.thread_display === null || row.thread_display === undefined ? null : <ThreadStateIcon display={row.thread_display} />
    : row.state !== null && isWorkState(row.state) ? <StateIcon state={row.state} label={t(`everything.states.${row.state}`, { defaultValue: t('everything.unknown') })} /> : null;
  const expandable = row.has_children && tree.filter.q === '' && tree.filter.recent === undefined;
  const open = expandable && (tree.all ? !tree.closed.has(key) : tree.opened.has(key));
  const name = row.group === null ? (row.name ?? t('everything.privatePlace')) : t(`everything.groups.${row.group}`);
  const label = row.place_label === null ? name : t('everything.placedName', { name, place: row.place_label });
  const pathOnly = row.my_access === 'path_only' && row.kind !== 'group';
  const rowRef = useRef<HTMLTableRowElement>(null);
  const actions: MenuEntry[] = [];
  if (row.href !== null) actions.push({ id: 'open', label: t('everything.open'), href: row.href, onSelect: () => undefined });
  if (row.href !== null) actions.push({ id: 'copy-link', label: t('places.menu.copyLink'), icon: <Copy aria-hidden />, onSelect: () => { void copyText(linkTo({ href: row.href ?? '' })); } });
  const shareKind = row.kind;
  if (row.can_share && shareKind !== 'group' && shareKind !== 'machine') actions.push({ id: 'share', label: t('everything.share'), onSelect: () => openAccess({ kind: shareKind, id: row.id, name }) });
  if (row.settings_href !== null) actions.push({ id: 'settings', label: t('everything.settings'), href: row.settings_href, onSelect: () => undefined });
  if (row.href !== null && row.path.length > 0 && ['org', 'project', 'topic', 'thread', 'document', 'chat'].includes(row.kind)) actions.push({ id: 'show-in-tree', label: t('navigation.showInTree'), onSelect: () => showInTree(row) });
  const press = (event: KeyboardEvent<HTMLTableRowElement>) => {
    if (event.target !== event.currentTarget) return;
    const rows = tree.rows;
    const at = rows.findIndex((entry) => entry.position === position);
    let target: VisibleItem | undefined;
    switch (event.key) {
      case 'ArrowDown': target = rows[at + 1]; break;
      case 'ArrowUp': target = rows[at - 1]; break;
      case 'Home': target = rows[0]; break;
      case 'End': target = rows.at(-1); break;
      case 'ArrowRight':
        if (expandable && !open) tree.toggle(key, true);
        else if (open && rows[at + 1]?.parentPosition === position) target = rows[at + 1];
        break;
      case 'ArrowLeft':
        if (open) tree.toggle(key, false);
        else target = rows.find((one) => one.position === parentPosition);
        break;
      case 'Enter':
        if (row.href !== null) rowRef.current?.querySelector<HTMLAnchorElement>('a[data-open]')?.click();
        else if (expandable) tree.toggle(key, !open);
        break;
      case ' ':
        if (tree.selection !== undefined && shareableRow(row)) tree.selection.toggle(row, !tree.selection.selected.has(key));
        else return;
        break;
      default: return;
    }
    event.preventDefault();
    if (target !== undefined) tree.jump(target.position);
  };
  return <>
    <ContextMenu label={t('everything.actions', { name })} entries={actions}><tr ref={(element) => { rowRef.current = element; measure?.(element); }} data-index={index} aria-rowindex={index + 2} role="row" data-everything-position={position} data-everything-row={key} data-parent-key={parentKey ?? ''} aria-level={depth + 1} aria-expanded={expandable ? open : undefined}
      aria-selected={tree.selection === undefined ? undefined : tree.selection.selected.has(key)}
      tabIndex={tree.active === position || (tree.active === null && first) ? 0 : -1} onFocus={() => tree.focus(position)} onKeyDown={press}
      className={`focus-inset ${flat ? 'everything-flat-row' : 'everything-tree-row grid grid-cols-2 border-b border-border py-2'} hover:bg-bg-muted group-data-[wide]/inventory:table-row group-data-[wide]/inventory:border-0 group-data-[wide]/inventory:py-0 ${stale ? 'opacity-60' : ''}`} data-selecting={tree.selection !== undefined || undefined}>
      {tree.selection !== undefined && <td role="gridcell" className={`${CELL} ${flat ? 'flat-choice' : 'col-start-1 row-start-1 z-(--layer-sticky) w-fit justify-self-start group-data-[wide]/inventory:w-auto'}`}>
        {shareableRow(row) && <Checkbox presentation="compact" label={<span className="sr-only">{t('everything.selectNamed', { name: label })}</span>} checked={tree.selection.selected.has(key)} onCheckedChange={(selected) => tree.selection?.toggle(row, selected)} />}
      </td>}
      <td role="gridcell" data-inventory-name className={`${CELL} ${flat ? 'flat-name' : 'col-span-2 col-start-1 row-start-1 self-start pr-[calc(var(--control-sm)+var(--spacing-3)+var(--spacing-2))] group-data-[wide]/inventory:pr-3'}`} style={flat ? undefined : { verticalAlign: 'top', paddingInlineStart: `min(25%, calc(var(--spacing-4) * ${depth} + var(--spacing-2)))` }}>
        <span className={`flex min-w-0 items-start gap-2 ${!flat && tree.selection !== undefined ? 'pl-8 group-data-[wide]/inventory:pl-0' : ''}`}>
          {!flat && (expandable ? <IconButton size="sm" label={t(open ? 'everything.collapse' : 'everything.expand', { name: label })} icon={open ? <ChevronDown aria-hidden /> : <ChevronRight aria-hidden />} aria-expanded={open} onClick={() => tree.toggle(key, !open)} /> : <span className="size-(--control-sm) shrink-0" aria-hidden />)}
          <span className="flex h-(--control-sm) shrink-0 items-center"><KindIcon row={row} activity={!flat || !tree.columns.includes('state')} /></span>
          <span data-row-text className={`flex min-w-0 flex-1 flex-col gap-1 group-data-[wide]/inventory:flex-row group-data-[wide]/inventory:flex-wrap group-data-[wide]/inventory:items-center group-data-[wide]/inventory:gap-x-2 ${flat ? '' : 'wrap-anywhere group-data-[wide]/inventory:min-w-[12ch] group-data-[wide]/inventory:wrap-normal'}`}>
            <Tooltip content={name}>{row.href === null
              ? <span title={name} tabIndex={0} className={`${flat ? 'truncate ' : ''}font-medium leading-(--control-sm) text-text`}>{name}</span>
              : <PathLink data-open title={name} aria-label={label} href={row.href} className={`${flat ? 'truncate ' : ''}rounded-md font-medium leading-(--control-sm) text-text underline-offset-2 hover:underline`}>{name}</PathLink>}</Tooltip>
            {row.place_label !== null && !tree.columns.includes('where') && <RowPlace value={place} />}
            <AsAdminMark of={row.admin_access?.place} responsive />
          </span>
          {!pathOnly && (row.kind === 'org' || row.kind === 'project' || row.kind === 'topic') && <ContainedThreadStateIcon id={row.id} />}
          {pathOnly && !tree.columns.includes('my_access') && <span className="flex shrink-0 items-center gap-1 text-xs text-text-subtle"><LockKeyhole className="size-4" aria-hidden />{t('everything.access.path_only')}</span>}
        </span>
      </td>
      {flat && recent === 'opened' && actor !== null && <td role="gridcell" className={`${CELL} flat-by flat-phone-by`}><span className="text-xs text-text-subtle">{t('everything.columns.activity_by')}</span><UserChip className="max-w-full" user={actor} {...(row.kind === 'group' || pathOnly ? {} : { thing: { kind: row.kind, id: row.id } })} /></td>}
      {tree.columns.filter((column) => column !== 'name').map((column) => <td role="gridcell" key={column} data-column={column} data-bare={!flat && (DEFAULT_COLUMNS as readonly Column[]).includes(column) || undefined} className={`${CELL} ${flat ? column === 'where' ? 'flat-place' : column === timeColumn ? 'flat-time' : column === 'activity_by' ? 'flat-by' : column === 'state' ? 'flat-state' : tree.extraColumns.includes(column) ? 'flat-extra' : 'flat-secondary' : row.kind === 'group' || pathOnly && column !== 'kind' && column !== 'my_access' ? 'hidden group-data-[wide]/inventory:table-cell' : 'block group-data-[wide]/inventory:table-cell'}`} data-empty={(column === 'activity_by' && actor === null) || (column === 'state' && state === null) || undefined}>
        {row.kind !== 'group' && (!pathOnly || column === 'kind' || column === 'my_access') && <>
          <span className={`${flat ? 'flat-field-label' : 'mb-1 block'} text-xs text-text-subtle group-data-[wide]/inventory:hidden`}>{t(`everything.columns.${column}`)}</span>
          {flat && column === 'where' ? <><span data-mobile-place><RowPlace value={place} /></span><span data-desktop-place className="min-w-0"><Cell column={column} row={row} onOwner={tree.onOwner} /></span></>
            : flat && (column === 'opened' || column === 'last_activity' || column === 'created') ? <RecordedTime column={column} row={row} />
              : flat && column === 'state' ? state ?? <span className="hidden group-data-[wide]/inventory:inline">—</span>
                : <Cell column={column} row={row} onOwner={tree.onOwner} />}
        </>}
      </td>)}
      <td role="gridcell" className={`${CELL} ${flat ? 'flat-actions' : 'col-start-2 row-start-1 self-start justify-self-end group-data-[wide]/inventory:table-cell'}`} style={flat ? undefined : { verticalAlign: 'top' }}>{actions.length > 0 && !pathOnly && <Menu label={t('everything.actions', { name })} entries={actions} trigger={<IconButton label={t('everything.actions', { name })} size="sm" icon={<MoreHorizontal aria-hidden />} />} />}</td>
    </tr></ContextMenu>
  </>;
});

export interface EverythingTableProps {
  extraColumns?: readonly Column[];
  selection?: EverythingSelection | undefined;
  reader: string;
  filter: EverythingFilter;
  columns: readonly Column[];
  parent?: string | null;
  expansion: 'all' | 'none' | 'manual';
  onSort: (column: Column) => void;
  onOwner?: ((owner: UserRef) => void) | undefined;
}

/** The table owns focus and expansion; a new filter starts at its first row. */
export function EverythingTable({ reader, filter, columns, extraColumns = [], parent = null, expansion, onSort, onOwner, selection: selecting }: EverythingTableProps) {
  const { t } = useTranslation();
  const [opened, setOpened] = useState<ReadonlySet<string>>(new Set());
  const [closed, setClosed] = useState<ReadonlySet<string>>(new Set());
  const scope = JSON.stringify([reader, parent, filter]);
  const [held, setHeld] = useState<{ scope: string; branches: ReadonlyMap<string | null, Branch> }>({ scope, branches: new Map() });
  const [focused, setFocused] = useState<{ scope: string; key: string } | null>(null);
  const [wanted, setWanted] = useState<{ scope: string; key: string } | null>(null);
  const [table, setTable] = useState<HTMLTableElement | null>(null);
  const [scroller, setScroller] = useState<HTMLDivElement | null>(null);
  const [margin, setMargin] = useState(0);
  if (held.scope !== scope) setHeld({ scope, branches: new Map() });
  const branches = useMemo(() => held.scope === scope ? held.branches : new Map<string | null, Branch>(), [held, scope]);
  const publish = useCallback((at: string | null, source: Branch | null) => setHeld((before) => {
    if (before.scope !== scope || before.branches.get(at) === source || source === null && !before.branches.has(at)) return before;
    const next = new Map(before.branches);
    if (source === null) next.delete(at); else next.set(at, source);
    return { scope, branches: next };
  }), [scope]);
  const isOpen = useCallback((row: EverythingRow) => row.has_children && filter.q === '' && filter.recent === undefined
    && (expansion === 'all' ? !closed.has(keyOf(row)) : opened.has(keyOf(row))), [filter.q, filter.recent, expansion, closed, opened]);
  const now = useNow();
  const timeZone = useAppearance((state) => state.timeZone);
  const recent = filter.recent;
  const groupingTime = recent === undefined ? 0 : now;
  const filtering = filter.kinds.length > 0 || filter.owner !== null || filter.createdFrom !== '' || filter.createdTo !== '' || (filter.activeFrom ?? '') !== '' || filter.participating === true || filter.adminAccess !== undefined;
  const entries = useMemo(() => visibleRows(branches, parent, isOpen, {
    empty: filter.q !== '' ? 'noMatches' : filtering ? 'noResults' : 'empty', filtering,
    order: (rows) => recent === undefined ? rows : groupedRecents(rows, recent, groupingTime, timeZone),
    heading: (row, previous) => {
      if (recent === undefined) return null;
      const group = recentGroup(recentAt(row, recent), groupingTime, timeZone);
      return previous === undefined || recentGroup(recentAt(previous, recent), groupingTime, timeZone) !== group ? group : null;
    },
  }), [branches, parent, isOpen, filter.q, filtering, recent, groupingTime, timeZone]);
  const rows = useMemo(() => entries.filter(isItem), [entries]);
  const active = focused?.scope === scope && rows.some((row) => row.position === focused.key) ? focused.key : null;
  const focus = (key: string) => setFocused((before) => before?.scope === scope && before.key === key ? before : { scope, key });
  const toggle = (key: string, open: boolean) => {
    if (expansion === 'all') setClosed((before) => { const next = new Set(before); if (open) next.delete(key); else next.add(key); return next; });
    else setOpened((before) => { const next = new Set(before); if (open) next.add(key); else next.delete(key); return next; });
  };
  const parents = new Set<string | null>([parent]);
  for (const entry of rows) if (isOpen(entry.row)) parents.add(entry.row.id);
  const loaded = [...new Map(rows.filter((entry) => shareableRow(entry.row)).map((entry) => [entry.key, entry.row])).values()];
  useLayoutEffect(() => {
    if (table === null) return;
    const viewport = table.closest<HTMLDivElement>('[data-scroll-allow="table"]');
    setScroller(viewport);
    const measure = () => setMargin(table.tHead?.offsetHeight ?? 0);
    measure();
    const observer = new ResizeObserver(measure);
    if (table.tHead !== null) observer.observe(table.tHead);
    return () => observer.disconnect();
  }, [table]);
  const retained = active === null ? -1 : entries.findIndex((entry) => entry.position === active);
  const windowed = rows.length > 50;
  // The measured library owns row positions; focus remains mounted outside the viewport too.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: entries.length, enabled: windowed, getScrollElement: () => scroller,
    getItemKey: (index) => entries[index]?.position ?? index,
    estimateSize: () => 72, overscan: 8, scrollMargin: margin, initialRect: { width: 0, height: 384 },
    rangeExtractor: (range) => {
      const visible = defaultRangeExtractor(range);
      return retained < 0 || visible.includes(retained) ? visible : [...visible, retained].sort((one, other) => one - other);
    },
  });
  const jump = (position: string) => {
    const index = entries.findIndex((entry) => entry.position === position);
    if (index < 0) return;
    focus(position); setWanted({ scope, key: position });
    if (windowed && scroller !== null) virtualizer.scrollToIndex(index, { align: 'auto' });
  };
  useLayoutEffect(() => {
    if (wanted?.scope !== scope || table === null) return;
    const target = Array.from(table.querySelectorAll<HTMLTableRowElement>('[data-everything-position]')).find((row) => row.dataset.everythingPosition === wanted.key);
    if (target !== undefined) { target.focus(); setWanted(null); }
  }, [wanted, table, entries, retained, scope]);
  const span = columns.length + 1 + (selecting === undefined ? 0 : 1);
  const emptyWords = { empty: t('everything.empty'), noMatches: t('everything.noMatches'), noResults: t('everything.noResults') };
  const line = (entry: Entry, index: number, measure?: (element: HTMLTableRowElement | null) => void): ReactNode => {
    if (entry.type === 'item') return <Row key={entry.position} row={entry.row} position={entry.position} parentKey={entry.parentKey}
      parentPosition={entry.parentPosition} depth={entry.depth} stale={entry.stale} first={rows[0]?.position === entry.position} index={index} measure={measure} />;
    let content: ReactNode;
    if (entry.type === 'pending') content = <SkeletonRows rows={3} />;
    else if (entry.type === 'heading') return <tr key={entry.position} ref={measure} data-index={index} role="row" aria-rowindex={index + 2}><th role="rowheader" colSpan={span} className="bg-bg-subtle px-3 pt-3 pb-2 text-left text-sm font-medium text-text-muted">{t('navigation.recentGroups.' + entry.heading)}</th></tr>;
    else if (entry.type === 'empty') content = emptyWords[entry.message];
    else if (entry.type === 'more') content = <Button size="sm" variant="ghost" pending={entry.source.loadingMore} onClick={() => entry.source.more()}>{t('everything.more')}</Button>;
    else content = entry.source.error instanceof ApiError && entry.source.error.status === 403
      ? <><p>{t('everything.refused')}</p><Button size="sm" asChild><PathLink href="/everything">{t('everything.openMine')}</PathLink></Button></>
      : <><ErrorAlert error={entry.source.error} /><Button size="sm" variant="ghost" onClick={() => entry.source.retry()}>{t('everything.retry')}</Button></>;
    return <tr key={entry.position} ref={measure} data-index={index} role="row" aria-rowindex={index + 2}><td role="gridcell" colSpan={span} className={CELL}>{content}</td></tr>;
  };
  const body: ReactNode[] = [];
  if (windowed) {
    let end = 0;
    const gap = (height: number, key: string) => height > 0 && <tr key={key} aria-hidden="true"><td colSpan={span} style={{ height, padding: 0, border: 0 }} /></tr>;
    for (const item of virtualizer.getVirtualItems()) {
      const entry = entries[item.index];
      if (entry === undefined) continue;
      body.push(gap(item.start - margin - end, 'before:' + String(item.index)));
      body.push(line(entry, item.index, virtualizer.measureElement)); end = item.end - margin;
    }
    body.push(gap(virtualizer.getTotalSize() - end, 'after'));
  } else entries.forEach((entry, index) => body.push(line(entry, index)));
  const unknownTotal = entries.some((entry) => entry.type === 'more' || entry.type === 'pending');
  const fixedRem = columns.reduce((sum, column) => sum + (column === 'name' ? 0 : column === 'where' ? PLACE_MIN_REM : COLUMN_REM[column]), ACTION_REM + (selecting === undefined ? 0 : CHOICE_REM));
  const tracks = [...(selecting === undefined ? [] : [String(CHOICE_REM) + 'rem']),
    ...columns.map((column) => column === 'name' ? 'minmax(12rem, 1fr)' : column === 'where' ? 'minmax(5rem, 1fr)' : String(COLUMN_REM[column]) + 'rem'), String(ACTION_REM) + 'rem'].join(' ');
  const requiredRem = fixedRem + 12;
  const [wide, setWide] = useState(false);
  useEffect(() => {
    const viewport = table?.closest<HTMLElement>('[data-scroll-allow="table"]');
    if (!viewport) return;
    const fit = (width: number) => {
      const rem = Number.parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
      setWide(width >= requiredRem * rem);
    };
    fit(viewport.clientWidth);
    if (typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(([entry]) => { if (entry) fit(entry.contentRect.width); });
    observer.observe(viewport);
    return () => observer.disconnect();
  }, [requiredRem, table]);
  const size = { '--inventory-min-width': String(fixedRem + 12) + 'rem', '--recent-min-width': String(fixedRem + 12) + 'rem', '--recent-columns': tracks } as CSSProperties;
  return <Tree.Provider value={{ reader, filter, columns, extraColumns, all: expansion === 'all', opened, closed, toggle, active, focus, jump, rows, onOwner, selection: selecting }}>
    {[...parents].map((at) => <BranchReader key={scope + ':' + (at ?? 'root')} reader={reader} parent={at} filter={filter} all={expansion === 'all'} publish={publish} clearSelection={selecting?.clear} />)}
    <table ref={setTable} data-wide={wide || undefined} data-table-layout={wide ? 'wide' : 'compact'} role="treegrid" aria-label={t('everything.tree')} aria-rowcount={windowed ? unknownTotal ? -1 : entries.length + 1 : undefined}
      className={'everything-table group/inventory w-full max-w-full border-separate border-spacing-0 ' + (wide ? 'table table-fixed ' : 'block ') + (recent === undefined ? '' : 'everything-recent-table')} style={size}>
      {recent === undefined && <colgroup className="hidden group-data-[wide]/inventory:table-column-group">{selecting !== undefined && <col style={{ width: String(CHOICE_REM) + 'rem' }} />}
        {columns.map((column) => <col key={column} style={column === 'name' ? undefined : { width: String(column === 'where' ? PLACE_MIN_REM : COLUMN_REM[column]) + 'rem' }} />)}<col style={{ width: String(ACTION_REM) + 'rem' }} /></colgroup>}
      {selecting !== undefined && <caption className="block px-3 py-2 text-left group-data-[wide]/inventory:hidden"><Button size="sm" variant="ghost" onClick={() => selecting.all(loaded)}>{t('everything.selectAll')}</Button></caption>}
      <thead className="sticky top-0 z-(--layer-sticky) hidden bg-surface group-data-[wide]/inventory:table-header-group"><tr role="row">
        {selecting !== undefined && <th role="columnheader" scope="col" className={CELL}><Button size="sm" variant="ghost" onClick={() => selecting.all(loaded)}>{t('navigation.recentAll')}</Button></th>}
        {columns.map((column) => <th role="columnheader" key={column} scope="col" className={CELL} aria-sort={filter.sort === COLUMN_SORT[column] ? (filter.direction === 'asc' ? 'ascending' : 'descending') : 'none'}>
          <button type="button" title={column === 'size' ? t('everything.sizeHint') : undefined} onClick={() => onSort(column)} className="flex items-center gap-2 rounded-md font-medium text-text whitespace-nowrap">
            {t(filter.recent === 'active' && column === 'last_activity' ? 'navigation.recentOrder.active' : 'everything.columns.' + column)}{filter.sort === COLUMN_SORT[column] && (filter.direction === 'asc' ? <ArrowUp className="size-4" aria-hidden /> : <ArrowDown className="size-4" aria-hidden />)}
          </button>
        </th>)}
        <th role="columnheader" scope="col" className={CELL}><span className="sr-only">{t('everything.rowActions')}</span></th>
      </tr></thead>
      <tbody className="block group-data-[wide]/inventory:table-row-group">{body}</tbody>
    </table>
  </Tree.Provider>;
}
