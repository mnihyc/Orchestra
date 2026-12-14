/** Virtualized main stream, history loading and stable scroll anchors.
 *
 * The conversation of a thread: its main stream in the order the items were made, in a column of at
 * most 820 px, drawn by the rows in view so that thousands of items scroll as smoothly as ten. It
 * follows new content while its reader is at the end; when they are not, it leaves them where they are
 * and says how much is new below. Scrolling to the top reads older items without moving what is on
 * screen. A link that names an item brings it into view and lights it for two seconds. The newest item
 * is marked read two seconds after it has been on screen with the tab in front.
 */
import { useCompactControls } from '@/features/workbench/Narrow';
import { Bot, LoaderCircle } from 'lucide-react';
import { type ReactNode, type Ref, useCallback, useDeferredValue, useEffect, useId, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { StateLine } from '@/ui/StateLine';
import { useStore } from 'zustand';

import { client } from '@/api/client';
import type { ThreadSync } from '@/generated/api-types';
import { fetchItems, markRead } from '@/api/threads';
import { captureThreadRead, isCurrentThreadRead, type ThreadReadCapture } from '@/api/threadRead';
import { type ItemSelection, NOT_PICKING, type PromptFocus, SHOW_WAITING_APPROVAL, type SelectPromptVersion, type TimelineContext, TimelineContextValue } from '@/features/timeline/context';
import { ConversationRow } from '@/features/timeline/ConversationRow';
import { usePromptFocus } from '@/features/timeline/usePromptFocus';
import { useTimelinePreferences } from '@/features/timeline/preferences';
import { buildRows, estimateRow, isStep, type Row, rowsBelow } from '@/features/timeline/rows';
import { timelineUi, useThreadUi } from '@/features/timeline/state';
import { keepTimelinePosition, readTimelinePosition } from './position';
import { reloadThread, useSocketStatus } from '@/realtime/live';
import { isCancellation } from '@/realtime/sync';
import { retryPause } from '@/lib/requests';
import { ThreadReadProvider, useThreadReadRef } from '@/realtime/threadReadContext';
import { resultThreadRead, threadReceipt, type ThreadReadRef } from '@/realtime/threadScope';
import { threadKeepsContent, threadReadOnly, threadTimelineFrame, threadViewOf, threadWriter, useThreadPart, useThreadView } from '@/realtime/stores/thread';
import { holds } from '@/lib/permissions';
import { useAfterDelay } from '@/lib/afterDelay';
import { Button } from '@/ui/Button';
import { EmptyState } from '@/ui/EmptyState';
import { ErrorState } from '@/ui/ErrorState';
import { InlineAlert } from '@/ui/InlineAlert';
import { SkeletonGroup, Skeleton } from '@/ui/Skeleton';
import { VirtualList, type VirtualListHandle } from '@/ui/VirtualList';

/** How long an item that a link named stays lit. */
const LIT_MS = 2_000;
/** How long the newest item has to have been on screen before it is marked read. */
const READ_AFTER_MS = 2_000;

/** The existing rows drawn from a stored snapshot, without live following, read markers, queues or conversation acts. */
export function StoredTimeline({ snapshot }: { snapshot: ThreadSync }) {
  const owner = useId();
  const read = useMemo(() => resultThreadRead(snapshot.thread.id, `inspection:${owner}`), [snapshot.thread.id, owner]);
  return <ThreadReadProvider read={read}><StoredHistory snapshot={snapshot} read={read} /></ThreadReadProvider>;
}

function StoredHistory({ snapshot, read }: { snapshot: ThreadSync; read: ThreadReadRef }) {
  const key = snapshot.thread.id;
  const preferences = useTimelinePreferences(key);
  const view = useThreadView(key);
  useEffect(() => {
    threadWriter.reset(read, snapshot, snapshot.has_older);
    return () => threadWriter.evict(read);
  }, [read, snapshot]);
  const rows = buildRows(view, { detail: preferences.detail, hideHistory: preferences.hideHistory, meId: null }).filter((row) => row.kind !== 'divider' && row.kind !== 'retainedMore');
  const context: TimelineContext = { threadId: key, threadName: snapshot.thread.name,
    inspection: { threadId: snapshot.thread.id, ...(snapshot.projection === undefined || snapshot.projection === null ? {} : { continuationId: snapshot.projection.viewed_continuation_id }) },
    detail: preferences.detail, hideHistory: preferences.hideHistory, layout: preferences.layout, setLayout: preferences.setLayout, meId: null, canInteract: false, canManage: false, live: false, lit: null, selection: NOT_PICKING };
  return <TimelineContextValue.Provider value={context}><ol role="list" className="mx-auto flex w-full max-w-(--reading-width) list-none flex-col gap-6 px-2 py-4" data-stored-timeline>{rows.map((row) => <li key={row.key}><ConversationRow row={row} /></li>)}</ol></TimelineContextValue.Provider>;
}

/** How an item is brought into view: where it stands (the middle, or the top of the view) and whether it is lit for a moment. */
export interface RevealOptions {
  align?: 'start' | 'center';
  highlight?: boolean;
}

/** Where the reader stands in the conversation: at its end or not, how many rows came since, and whether the newest part is still to be read. */
export interface FollowState {
  atEnd: boolean;
  away: number;
  ahead: boolean;
}

export interface TimelineHandle {
  /** Brings an item into view (reading it from the server if it is not held). */
  scrollToItem: (itemId: string, options?: RevealOptions) => void;
  /** Brings the newest end into view. */
  scrollToEnd: () => void;
  /** Rows in view, for the bar that says an approval waits off screen. */
  visibleItemIds: () => ReadonlySet<string>;
}

export interface TimelineProps {
  /** Main thread controls and rows can share their view viewport. */
  viewport?: HTMLDivElement | null;
  /** The opening has painted and may now read earlier history to fill its pane. */
  fillAfterPaint?: boolean;
  threadId: string;
  /** A retained tab behind another does not mark its items read. */
  shown?: boolean;
  /** An item the address names. */
  item: string | null;
  /** The other items the address names, lit with it: a link to a selection. */
  items?: readonly string[] | null;
  /** What stands in an empty conversation after "Send the first message": the binding summary, or the way to choose one. */
  empty: ReactNode;
  /** The ids of the items in view, as they change. */
  onVisible?: (ids: ReadonlySet<string>) => void;
  /** The item at the top of the view, as it changes: a row's own item, or the first of the items a line stands for. */
  onTop?: (itemId: string | null) => void;
  /** Where the reader stands in the conversation, as it changes; the screen draws the button that goes to the end. */
  onFollow?: (state: FollowState) => void;
  /** Whether the view keeps the end in sight while the reader is at it (the default); the screen pauses it while a sent message holds the top. */
  follow?: boolean;
  /** The items being picked, to forward, quote or discuss: the screen holds them, the items show them. */
  selection?: ItemSelection;
  onVersionSelect?: SelectPromptVersion | undefined;
  focusPrompt?: PromptFocus | null | undefined;
  /** Version browsing keeps its prompt in place; ordinary permalinks still briefly identify their target. */
  highlightLink?: boolean;
  pinApprovals?: boolean;
  ref?: Ref<TimelineHandle>;
}

interface RevealedItems {
  captured: ThreadReadCapture;
  ids: ReadonlySet<string>;
  named: ReadonlySet<string>;
  target: string;
  highlight: boolean;
  align: 'start' | 'center';
}

function Skeletons() {
  return (
    <SkeletonGroup className="mx-auto flex w-full max-w-(--reading-width) flex-col gap-6 px-4 py-6">
      {[0, 1, 2].map((row) => (
        <div key={row} className="flex gap-3">
          <Skeleton className="size-(--avatar-message) rounded-full" />
          <div className="flex flex-1 flex-col gap-2">
            <Skeleton className="h-3 w-(--skeleton-line)" />
            <Skeleton className="h-4 w-3/4" />
            <Skeleton className="h-4 w-1/2" />
          </div>
        </div>
      ))}
    </SkeletonGroup>
  );
}

export function Timeline({ viewport, fillAfterPaint = false, threadId, shown = true, item: linked, items: alsoLinked = null, empty, onVisible, onTop, onFollow, follow = true, selection = NOT_PICKING, onVersionSelect, focusPrompt, highlightLink = true, pinApprovals = false, ref }: TimelineProps) {
  const compact = useCompactControls();
  const { t } = useTranslation();
  const read = useThreadReadRef(threadId);
  const view = useThreadPart(threadId, threadTimelineFrame);
  const preferences = useTimelinePreferences(threadId);
  const ui = useThreadUi(threadId);
  const meId = useStore(client.session, (state) => state.userId);
  const socket = useSocketStatus();
  const thread = view.thread;
  const readOnly = threadReadOnly(view);
  // Rows stay while the conversation is read again; decisions that need the fresh read wait for it.
  const kept = threadKeepsContent(view);
  const list = useRef<VirtualListHandle>(null);
  const root = useRef<HTMLDivElement>(null);
  const bringing = useRef<AbortController | null>(null);
  const revealCleanup = useRef<() => void>(() => undefined);
  useEffect(() => () => { bringing.current?.abort(); revealCleanup.current(); }, [read]);
  usePromptFocus(root, focusPrompt, view.order);
  const [lit, setLit] = useState<ReadonlySet<string> | null>(null);
  const later = useAfterDelay();
  const [seen, setSeen] = useState<string | null>(null);
  const [atEnd, setAtEnd] = useState(true);
  const [restored] = useState(() => readTimelinePosition(read, view.read?.selection ?? null));
  // A view that is put away and shown again keeps this state and its list, but not the list's place: the list begins again, and
  // begins where the reader's place is kept now, not where it was kept when this view first opened.
  const [putAway, setPutAway] = useState(false);
  useEffect(() => () => setPutAway(true), []);
  const [positionRead, setPositionRead] = useState<'waiting' | 'done' | 'failed'>(restored?.atEnd === false && restored.item !== null && linked === null ? 'waiting' : 'done');
  const linkKey = linked === null ? null : `${threadId}\u0000${linked}`;
  const [linkIntent, setLinkIntent] = useState({ key: linkKey, dismissed: false });
  if (linkIntent.key !== linkKey) setLinkIntent({ key: linkKey, dismissed: false });
  const linkActive = linked !== null && (linkIntent.key !== linkKey || !linkIntent.dismissed);
  const [failedLink, setFailedLink] = useState<string | null>(null);
  const requestScope = `${view.read?.lifetime ?? 0}:${view.read?.epoch ?? 0}`;
  const tail = viewport !== undefined && viewport !== null && view.loaded === 'tail' && linked === null && follow && restored?.atEnd !== false;
  const [partialOpening, setPartialOpening] = useState<string | null>(null);
  if (tail && view.hasOlder && partialOpening !== requestScope) setPartialOpening(requestScope);
  const alignTail = tail && partialOpening === requestScope;
  const [older, setOlder] = useState({ scope: requestScope, loading: false, failed: false });
  const olderRequest = useRef<{ scope: string; before: number } | null>(null);
  const firstSeq = view.items.get(view.order[0] ?? '')?.seq_created;
  const historyReady = view.read === null || view.read.ready || view.read.provisional;
  const loadingOlder = older.scope === requestScope && older.loading;
  const olderFailed = older.scope === requestScope && older.failed;
  // After a read of older items really failed, the reader's next scroll to the top does not ask again at once: it waits as long as
  // a read waits between its attempts (one, two, four seconds), and Try again does not wait.
  const olderPause = useRef({ failures: 0, until: 0 });
  const visible = useRef<ReadonlySet<string>>(new Set());
  const sideRevealed = useRef<{ threadId: string; request: number } | null>(null);
  const bringRequest = useRef(0);
  const [revealed, setRevealed] = useState<RevealedItems | null>(null);
  const brought = useRef<RevealedItems | null>(null);
  const revealedIds = revealed !== null && isCurrentThreadRead(revealed.captured) ? revealed.ids : undefined;

  const rows = useMemo<Row[]>(
    // What the thread is doing now stands in the dock, as the one line there; the conversation ends with its last item.
    () => buildRows(view, { detail: preferences.detail, hideHistory: preferences.hideHistory, meId, pinned: pinApprovals && (!readOnly || kept), ...(revealedIds === undefined ? {} : { revealed: revealedIds }) }),
    // The rows depend on these parts of the view and on nothing else.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [view.order, view.items, view.retainedInputs, view.retainedCursors, view.turns, view.thread, view.read, view.hasOlder, view.hasNewer, view.openedReadSeq, view.openedSeq, preferences.detail, preferences.hideHistory, meId, revealedIds, pinApprovals, readOnly, kept],
  );
  // A new row can be expensive or suspend on its renderer. Commit Stop and the current
  // rows first, then let React render appended rows as interruptible work.
  const presentation = useMemo(() => ({ rows, read, requestScope, detail: preferences.detail, hideHistory: preferences.hideHistory }),
    [rows, read, requestScope, preferences.detail, preferences.hideHistory]);
  const previous = useDeferredValue(presentation);
  const append = previous !== presentation && previous.read === read && previous.requestScope === requestScope
    && previous.detail === preferences.detail && previous.hideHistory === preferences.hideHistory
    && view.loaded === 'tail' && !readOnly && thread?.state === 'running' && atEnd && follow && linked === null
    && !selection.active && (focusPrompt === null || focusPrompt === undefined) && revealedIds === undefined && positionRead === 'done'
    && previous.rows.length < rows.length && previous.rows.every((row, index) => row.key === rows[index]?.key);
  // Always draw the latest admitted data for these keys, including withdrawals and changes of authority.
  const displayedCount = append ? previous.rows.length : rows.length;
  // The read around the place the reader left is started once. What it waits on is whether the item is held, not the rows
  // that come and go as the thread moves: a read restarted by every live row would be cancelled by the next one for ever.
  const restoredItem = restored === null ? null : restored.item;
  const restoredHeld = restoredItem !== null && view.items.has(restoredItem);
  if (positionRead === 'waiting' && restoredHeld) setPositionRead('done');
  useEffect(() => {
    if (positionRead !== 'waiting' || view.loaded === 'none' || restoredItem === null || restoredHeld) return;
    const captured = captureThreadRead(read);
    const controller = new AbortController();
    fetchItems(read, { around: restoredItem }, undefined, controller.signal).then((reply) => {
      if (!isCurrentThreadRead(captured) || controller.signal.aborted) return;
      threadWriter.window(read, reply.items, reply.has_older, reply.has_newer, threadReceipt(reply) ?? captured, reply);
      setPositionRead('done');
    }).catch(() => { if (isCurrentThreadRead(captured) && !controller.signal.aborted) setPositionRead('failed'); });
    return () => controller.abort();
  }, [positionRead, view.loaded, restoredItem, restoredHeld, read]);
  const threadName = thread?.name ?? '';
  const canInteract = !readOnly && holds(thread?.access, 'thread.interact');
  const canManage = !readOnly && holds(thread?.access, 'thread.manage');
  const context = useMemo<TimelineContext>(
    () => ({
      threadId,
      threadName,
      detail: preferences.detail,
      hideHistory: preferences.hideHistory,
      ...(revealedIds === undefined ? {} : { revealed: revealedIds }),
      pinApprovals: pinApprovals && (!readOnly || kept),
      layout: preferences.layout,
      setLayout: preferences.setLayout,
      meId,
      canInteract,
      canManage,
      readOnly,
      onVersionSelect,
      live: socket.phase === 'ready' && !kept,
      lit,
      selection: readOnly ? NOT_PICKING : selection,
    }),
    [threadId, threadName, canInteract, canManage, preferences.detail, preferences.layout, preferences.setLayout, meId, socket.phase, lit, selection, readOnly, kept, onVersionSelect, pinApprovals, preferences.hideHistory, revealedIds],
  );

  // New rows below the reader's place: the rows that stand after the last one the reader had in view at the end. Rows that came in
  // above (older ones read in, a group that folded) are not new, and a reader who never was at the end has seen none come.
  const lastKey = rows.at(-1)?.key ?? null;
  if (atEnd && seen !== lastKey) setSeen(lastKey);
  const away = atEnd ? 0 : rowsBelow(rows, seen);
  const ahead = view.loaded === 'window' && view.hasNewer;
  // A window that does not reach the newest rows holds what came since without showing it: the button says how many came.
  const arrived = useMemo(() => {
    if (!ahead) return 0;
    const shown = new Set(view.order);
    const last = view.items.get(view.order.at(-1) ?? '')?.seq_created ?? 0;
    let count = 0;
    for (const item of view.items.values()) if (item.stream === 'main' && item.seq_created > last && !shown.has(item.id)) count += 1;
    return count;
  }, [ahead, view.items, view.order]);
  const rowsAway = view.loaded === 'window' ? arrived : away;
  useEffect(() => { onFollow?.({ atEnd, away: rowsAway, ahead }); }, [onFollow, atEnd, rowsAway, ahead]);

  // Older items, read when the reader comes to the top. A read that was cancelled or overtaken (the reader went on scrolling, the
  // history was replaced) is no failure and leaves nothing on the screen; one that failed leaves a small line, and the
  // conversation stays where it is.
  const readOlder = useCallback(() => {
    if (!historyReady || !view.hasOlder || loadingOlder || firstSeq === undefined || olderRequest.current?.scope === requestScope) return;
    const captured = captureThreadRead(read);
    const request = { scope: requestScope, before: firstSeq };
    olderRequest.current = request;
    const current = (receipt = captured) => {
      const held = threadViewOf(read);
      return olderRequest.current === request && isCurrentThreadRead(receipt)
        && held.items.get(held.order[0] ?? '')?.seq_created === request.before;
    };
    setOlder({ scope: requestScope, loading: true, failed: false });
    fetchItems(read, { before: firstSeq, stream: 'main' })
      .then((reply) => {
        const receipt = threadReceipt(reply) ?? captured;
        if (!current(receipt)) return;
        if (reply.has_older && !reply.items.some((row) => row.stream === 'main' && row.seq_created < firstSeq)) {
          throw new Error('The older page did not advance its position');
        }
        olderPause.current = { failures: 0, until: 0 };
        threadWriter.older(read, reply.items, reply.has_older, receipt, reply);
      })
      .catch((error: unknown) => {
        if (!current() || isCancellation(error)) return;
        olderPause.current = { failures: olderPause.current.failures + 1, until: Date.now() + retryPause(olderPause.current.failures) };
        setOlder({ scope: requestScope, loading: false, failed: true });
      })
      .finally(() => {
        if (olderRequest.current !== request) return;
        olderRequest.current = null;
        setOlder((held) => held.scope === requestScope ? { ...held, loading: false } : held);
      });
  }, [historyReady, view.hasOlder, firstSeq, loadingOlder, read, requestScope]);
  const loadOlder = useCallback(() => {
    if (Date.now() < olderPause.current.until) return;
    readOlder();
  }, [readOlder]);
  // A full page of tool steps can fold to just one line above the final answer. When
  // there is room above that answer, bring in an earlier page without a wheel gesture.
  // A page that adds no visible height ends automatic paging of a long run of folded work.
  const filled = useRef<{ scope: string; cursor: number; height: number } | null>(null);
  const pinEnd = useRef<{ scope: string; cursor: number } | null>(null);
  useLayoutEffect(() => {
    const pending = pinEnd.current;
    if (pending === null) return;
    if (!shown || !alignTail || pending.scope !== requestScope || olderFailed) {
      pinEnd.current = null;
    } else if (firstSeq !== undefined && firstSeq < pending.cursor) {
      // Prepending can replace the first folded row, so the virtualizer can lose its
      // anchor. The page filled from the bottom; hold that end while new rows measure.
      pinEnd.current = null;
      list.current?.scrollToEnd();
    }
  }, [shown, alignTail, requestScope, olderFailed, firstSeq]);
  useEffect(() => {
    if (viewport === undefined || viewport === null) return;
    const release = () => { pinEnd.current = null; };
    const events = ['wheel', 'touchstart', 'keydown', 'pointerdown', 'focusin'] as const;
    for (const event of events) viewport.addEventListener(event, release, { passive: true });
    return () => {
      release();
      for (const event of events) viewport.removeEventListener(event, release);
    };
  }, [viewport]);
  useEffect(() => {
    const list = root.current;
    const space = list?.parentElement ?? null;
    if (!alignTail || !fillAfterPaint || !shown || !historyReady || !view.hasOlder || firstSeq === undefined
      || loadingOlder || olderFailed || list === null || space === null) return;
    const fill = () => {
      // A short folded page cannot be scrolled away from, even if the virtual list last
      // reported its end before the rows and the surrounding controls were measured.
      if (!atEnd && viewport.scrollHeight > viewport.clientHeight + 1) return;
      const height = list.offsetHeight;
      if (height === 0 || space.clientHeight <= height + 1) return;
      const last = filled.current;
      if (last?.scope === requestScope && (last.cursor === firstSeq || height <= last.height)) return;
      filled.current = { scope: requestScope, cursor: firstSeq, height };
      pinEnd.current = filled.current;
      loadOlder();
    };
    const frame = requestAnimationFrame(fill);
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(fill);
    observer?.observe(viewport);
    observer?.observe(space);
    observer?.observe(list);
    return () => { cancelAnimationFrame(frame); observer?.disconnect(); };
  }, [alignTail, fillAfterPaint, shown, atEnd, viewport, historyReady, view.hasOlder, firstSeq, loadingOlder, olderFailed, requestScope, loadOlder]);
  const loadOlderAgain = useCallback(() => {
    olderPause.current.until = 0;
    readOlder();
  }, [readOlder]);

  // A link names an item: it is brought into view, from the server if the page does not hold it.
  const bring = useCallback(
    (itemId: string, also: readonly string[] = [], highlight = true, align: 'start' | 'center' = 'center') => {
      bringing.current?.abort();
      revealCleanup.current();
      const controller = new AbortController();
      bringing.current = controller;
      const captured = captureThreadRead(read);
      const current = () => !controller.signal.aborted && isCurrentThreadRead(captured);
      setFailedLink(null);
      const request = ++bringRequest.current;
      const show = () => {
        if (!current() || request !== bringRequest.current) return;
        setFailedLink(null);
        setRevealed((current) => {
          const ids = new Set(current !== null && isCurrentThreadRead(current.captured) ? current.ids : []);
          const named = new Set([itemId, ...also]);
          for (const id of named) ids.add(id);
          return { captured, ids, named, target: itemId, highlight, align };
        });
      };
      if (threadViewOf(read).items.has(itemId)) {
        show();
        return;
      }
      fetchItems(read, { around: itemId }, undefined, controller.signal)
        .then((reply) => {
          if (!current()) return;
          threadWriter.window(read, reply.items, reply.has_older, reply.has_newer, threadReceipt(reply) ?? captured, reply);
          show();
        })
        .catch((error: unknown) => { if (current() && !isCancellation(error)) setFailedLink(itemId); });
    },
    [read],
  );
  // Explicit visibility is committed first. Wait for the actual child to mount, then align it inside its own viewport.
  useEffect(() => {
    if (revealed === null || brought.current === revealed || !isCurrentThreadRead(revealed.captured)) return;
    const controller = bringing.current;
    if (controller === null || controller.signal.aborted) return;
    const current = () => bringing.current === controller && !controller.signal.aborted && isCurrentThreadRead(revealed.captured);
    const destination = rows.find((row) => row.key === revealed.target
      || ((row.kind === 'markers' || row.kind === 'start' || row.kind === 'work') && row.ids.includes(revealed.target)));
    if (destination === undefined) {
      const frame = requestAnimationFrame(() => { if (current()) setFailedLink(revealed.target); });
      return () => cancelAnimationFrame(frame);
    }
    const target = threadViewOf(read).items.get(revealed.target);
    if (target !== undefined && isStep(target)) timelineUi.revealStep(read, target.id);
    if (destination.kind === 'work') timelineUi.setStep(read, destination.key, true);
    let frame = 0;
    const scroll = viewport ?? list.current?.element() ?? null;
    const events = ['wheel', 'touchstart', 'pointerdown', 'keydown'] as const;
    const stop = () => {
      observer?.disconnect(); cancelAnimationFrame(frame);
      for (const event of events) scroll?.removeEventListener(event, cancel);
    };
    const cancel = () => { controller.abort(); stop(); };
    const locate = () => {
      if (!current()) { stop(); return; }
      const element = root.current?.querySelector<HTMLElement>(`[data-item="${CSS.escape(revealed.target)}"]`);
      if (element === undefined || element === null) { list.current?.scrollToKey(destination.key, revealed.align); return; }
      if (scroll !== null) {
        const box = element.getBoundingClientRect(), visible = scroll.getBoundingClientRect();
        const top = scroll.scrollTop + box.top - visible.top + (revealed.align === 'center' ? box.height / 2 - visible.height / 2 : 0);
        scroll.scrollTo({ top: Math.max(0, top), behavior: 'auto' });
      } else element.scrollIntoView({ block: revealed.align, behavior: 'auto' });
      brought.current = revealed;
      stop();
      if (revealed.highlight) {
        const lighted = revealed.named;
        setLit(lighted);
        later(() => setLit((held) => held === lighted ? null : held), LIT_MS);
      }
    };
    const schedule = () => { cancelAnimationFrame(frame); frame = requestAnimationFrame(locate); };
    const observer = typeof MutationObserver === 'undefined' ? null : new MutationObserver(schedule);
    observer?.observe(root.current ?? scroll ?? document.body, { childList: true, subtree: true });
    for (const event of events) scroll?.addEventListener(event, cancel, { passive: true });
    revealCleanup.current = stop;
    list.current?.scrollToKey(destination.key, revealed.align);
    schedule();
    return stop;
  }, [revealed, rows, later, read, viewport]);
  const jump = useCallback(() => {
    bringing.current?.abort(); revealCleanup.current();
    // The end of a historical window is not the conversation's newest end. Once
    // the reader leaves a permalink, its old target must not hide the fresh tail.
    setLinkIntent({ key: linkKey, dismissed: true });
    bringRequest.current += 1;
    setRevealed(null);
    setFailedLink(null);
    setLit(null);
    if (view.loaded === 'window' && view.hasNewer) reloadThread(read);
    list.current?.scrollToEnd();
  }, [linkKey, read, view.loaded, view.hasNewer]);
  const reveal = useCallback((itemId: string, options?: RevealOptions) => {
    // A waiting approval has no row: it stands in the card above the composer, which shows that one.
    const held = threadViewOf(read).items.get(itemId);
    if (pinApprovals && held?.kind === 'approval' && held.status === 'pending') {
      root.current?.closest('[data-screen="thread"]')?.dispatchEvent(new CustomEvent(SHOW_WAITING_APPROVAL, { detail: itemId }));
      return;
    }
    bring(itemId, [], options?.highlight ?? true, options?.align ?? 'center');
  }, [bring, pinApprovals, read]);
  useImperativeHandle(ref, () => ({ scrollToItem: reveal, scrollToEnd: jump, visibleItemIds: () => visible.current }), [reveal, jump]);
  useEffect(() => {
    if (linked === null || !linkActive || view.loaded === 'none') return;
    const frame = requestAnimationFrame(() => bring(linked, alsoLinked ?? [], highlightLink));
    return () => cancelAnimationFrame(frame);
    // Only a new link brings its item; the conversation growing does not.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [linked, linkActive, view.loaded === 'none', highlightLink]);

  useEffect(() => {
    const focus = ui.sideFocus;
    if (!shown || focus === undefined || (sideRevealed.current?.threadId === threadId && sideRevealed.current.request === focus.request)) return;
    const marker = view.order.find((id) => {
      const held = view.items.get(id);
      return held?.kind === 'marker' && held.payload.marker === 'side_started' && held.payload.data.side.id === focus.id;
    });
    if (marker === undefined) return;
    const frame = requestAnimationFrame(() => {
      sideRevealed.current = { threadId, request: focus.request };
      bring(marker);
    });
    return () => cancelAnimationFrame(frame);
  }, [ui.sideFocus, shown, threadId, view.order, view.items, bring]);

  // The newest item is marked read once it has been on screen, with the tab in front, for two seconds.
  const newest = view.order.length === 0 ? 0 : Math.max(view.thread?.seq ?? 0, view.items.get(view.order[view.order.length - 1] ?? '')?.seq_updated ?? 0);
  useEffect(() => {
    if (!shown || !atEnd || append || newest === 0 || view.loaded === 'window') return;
    const known = view.thread?.my_last_read_seq ?? 0;
    if (newest <= known) return;
    const timer = setTimeout(() => {
      if (document.visibilityState === 'visible') void markRead(read, newest).catch(() => undefined);
    }, READ_AFTER_MS);
    return () => clearTimeout(timer);
  }, [shown, atEnd, append, newest, read, view.loaded, view.thread?.my_last_read_seq]);

  // Home, End, Page Up, Page Down and Space move the conversation as they would a page, while no field, menu, dialog or list has
  // the keyboard (the page's body has it, or the conversation itself). End also follows the newest row again.
  useEffect(() => {
    if (!shown) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.ctrlKey || event.metaKey || event.altKey) return;
      if (!['Home', 'End', 'PageUp', 'PageDown', ' '].includes(event.key) || (event.shiftKey && event.key !== ' ')) return;
      const target = event.target as HTMLElement | null;
      if (target === null || root.current === null) return;
      const bare = target === document.body || target === document.documentElement;
      if (!bare && !root.current.contains(target)) return;
      if (target.isContentEditable || target.closest(KEY_OWNERS) !== null) return;
      if (bare && document.querySelector('dialog[open], [role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]') !== null) return;
      const rect = root.current.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) return;
      const scroll = viewport ?? list.current?.element() ?? null;
      if (scroll === null) return;
      event.preventDefault();
      if (event.key === 'End') { jump(); return; }
      const up = event.key === 'Home' || event.key === 'PageUp' || (event.key === ' ' && event.shiftKey);
      // The list hears the reader's hand on its own element: the same word it hears from a key pressed inside it.
      if (up) scroll.dispatchEvent(new KeyboardEvent('keydown', { key: event.key === ' ' ? 'PageUp' : event.key }));
      const page = Math.max(40, scroll.clientHeight * 0.875);
      if (event.key === 'Home') scroll.scrollTo({ top: 0 });
      else scroll.scrollBy({ top: up ? -page : page });
    };
    document.addEventListener('keydown', onKey);
    return () => document.removeEventListener('keydown', onKey);
  }, [jump, shown, viewport]);

  const rowKey = useCallback((index: number) => rows[index]?.key ?? String(index), [rows]);
  const estimateSize = useCallback((index: number) => {
    const row = rows[index];
    return row === undefined ? 48 : estimateRow(row, threadViewOf(read).items);
  }, [rows, read]);
  const renderRow = useCallback((index: number): ReactNode => {
    const row = rows[index];
    if (row === undefined) return null;
    return (
      <div className="mx-auto w-full max-w-(--reading-width) px-4" style={{ paddingTop: row.kind === 'footer' ? 0 : 'calc(var(--message-gap) / 2)', paddingBottom: 'calc(var(--message-gap) / 2)' }}>
        <ConversationRow row={row} />
      </div>
    );
  }, [rows]);

  // A link to an item that is not held: nothing of the newest part is shown while the stretch around the item is read.
  const waitingForLink = linked !== null && linkActive && failedLink !== linked && !view.items.has(linked);
  if (view.loaded === 'none' || waitingForLink || positionRead === 'waiting') {
    if (view.closed !== null) return null;
    if (view.error !== null) return <ErrorState className="h-full" error={view.error} onRetry={() => reloadThread(read)} />;
    return <Skeletons />;
  }

  if (rows.length === 0) {
    return (
      <div className={viewport === undefined ? "flex h-full items-center-safe justify-center overflow-y-auto px-4" : "flex h-full min-h-16 items-center-safe justify-center px-4"}>
        <EmptyState compact={compact}
          icon={<Bot aria-hidden />}
          title={t(readOnly ? 'messageVersions.empty' : 'timeline.empty.title')}
          description={readOnly ? undefined : t('timeline.empty.about')}
          action={readOnly ? undefined : empty}
        />
      </div>
    );
  }

  return (
    <TimelineContextValue.Provider value={context}>
      <div ref={root} className={viewport === undefined ? "relative flex h-full min-h-0 flex-col" : alignTail ? "relative mt-auto flex min-h-16 flex-col" : "relative flex min-h-16 flex-col"}>
        {failedLink !== null && <InlineAlert tone="info">{t('timeline.itemUnavailable')}</InlineAlert>}
        {(loadingOlder || olderFailed) && (
          <div className="absolute top-2 left-1/2 z-(--layer-sticky) -translate-x-1/2">
            {loadingOlder ? (
              <span role="status" className="flex items-center gap-2 rounded-full border border-border bg-surface-raised px-3 py-1 text-xs text-text-muted shadow-sm">
                <LoaderCircle className="animate-spin" aria-hidden /> {t('timeline.loadingEarlier')}
              </span>
            ) : (
              <StateLine role="alert" tone="danger" compact className="shadow-sm" message={t('timeline.earlierFailed')}
                action={<Button size="sm" variant="ghost" onClick={loadOlderAgain}>{t('common.tryAgain')}</Button>} />
            )}
          </div>
        )}
        {displayedCount > 0 && <VirtualList
          ref={list}
          viewport={viewport}
          label={t('timeline.label')}
          className={viewport === undefined ? "h-full min-h-0 overflow-y-auto" : "min-h-16"}
          count={displayedCount}
          // A folded turn can mount a whole toolbar. Keep one neighbour at the latest answer
          // for keyboard travel, and the normal scroll buffer while reading older turns.
          {...(atEnd && follow && !linkActive && positionRead === 'done' ? { overscan: 1 } : {})}
          startAtEnd={!linkActive || failedLink === linked}
          initialPosition={linked === null && positionRead === 'done' ? (putAway ? readTimelinePosition(read, view.read?.selection ?? null) : restored) : null}
          keyOf={rowKey}
          estimate={estimateSize}
          render={renderRow}
          olderCursor={historyReady && view.hasOlder && !loadingOlder && !olderFailed ? firstSeq : undefined}
          onNearStart={loadOlder}
          onAtEnd={setAtEnd}
          follow={follow}
          onPosition={(position, own) => {
            // Only the reader's own scrolling writes a place; a jump or a follow to the end only clears it.
            if (own && !position.atEnd) return;
            const row = rows.find((row) => row.key === position.key);
            keepTimelinePosition(read, view.read?.selection ?? null, { ...position, item: rowItem(row) });
          }}
          onRange={(first, last) => {
            const ids = new Set<string>();
            for (let at = first; at <= last; at += 1) {
              const row = rows[at];
              if (row?.kind === 'item' || row?.kind === 'side') ids.add(row.id);
            }
            visible.current = ids;
            onVisible?.(ids);
            onTop?.(rowItem(rows[first]));
          }}
        />}
      </div>
    </TimelineContextValue.Provider>
  );
}

/** What uses these keys itself: a field, a button, a link, a menu, a list, a tab, a slider or a dialog. */
const KEY_OWNERS = 'input, textarea, select, button, a[href], summary, [contenteditable="true"], [role="button"], [role="link"], [role="menu"], [role="menuitem"], [role="listbox"], [role="option"], [role="tab"], [role="slider"], [role="combobox"], [role="dialog"], [role="alertdialog"], [role="tree"], [role="grid"], [role="switch"], [role="checkbox"], [role="radio"], [role="textbox"]';

/** The item a row is at: its own, or the first of those a line stands for; for the end of a turn, the message it answers. */
function rowItem(row: Row | undefined): string | null {
  if (row === undefined) return null;
  switch (row.kind) {
    case 'item':
    case 'side':
      return row.id;
    case 'work':
    case 'markers':
    case 'start':
      return row.ids[0] ?? null;
    case 'footer':
      return row.inputItemId ?? null;
    case 'retained':
      return row.input.after_item;
    case 'retainedMore':
      return row.group.after_item;
    case 'unsent':
      return null;
    default:
      return null;
  }
}
