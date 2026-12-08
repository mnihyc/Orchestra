/** The oldest waiting decision is one compact card immediately above this screen's composer; the others wait behind it, one at a time. */
import { useQueries } from '@tanstack/react-query';
import { ChevronLeft, ChevronRight } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useStore } from 'zustand';
import { client } from '@/api/client';
import { approvalQuery } from '@/api/approvals';
import { approvalAtItem } from '@/features/approvals/current';
import { NOT_PICKING, SHOW_WAITING_APPROVAL, TimelineContextValue, type TimelineContext } from '@/features/timeline/context';
import { ApprovalCard } from '@/features/timeline/items/Approval';
import { useTimelinePreferences } from '@/features/timeline/preferences';
import type { Item, Thread } from '@/generated/api-types';
import { holds } from '@/lib/permissions';
import { IconButton } from '@/ui/IconButton';
import { useSocketStatus } from '@/realtime/live';
import { threadKeepsContent, threadReadOnly, threadRowFrame, useThreadPart } from '@/realtime/stores/thread';

type ApprovalItem = Extract<Item, { kind: 'approval' }>;

export function PinnedApprovals({ threadId }: { threadId: string }) {
  const view = useThreadPart(threadId, threadRowFrame);
  const items = useMemo(() => view.order.flatMap((id) => {
    const item = view.items.get(id);
    return item?.kind === 'approval' && item.status === 'pending' ? [item] : [];
  }), [view.order, view.items]);
  // A waiting decision stays shown while the conversation is read again; it is answered once the fresh read is in.
  const kept = threadKeepsContent(view);
  if (items.length === 0 || threadReadOnly(view) && !kept || view.closed !== null || view.thread === null || view.thread.archived) return null;
  return <WaitingDecisions thread={view.thread} threadId={threadId} items={items} fresh={view.error === null && !kept} />;
}

function WaitingDecisions({ thread, threadId, items, fresh }: { thread: Thread; threadId: string; items: ApprovalItem[]; fresh: boolean }) {
  const preferences = useTimelinePreferences(threadId);
  const socket = useSocketStatus();
  const meId = useStore(client.session, (state) => state.userId);
  const observed = useQueries({ queries: items.map((item) => ({ ...approvalQuery(item.payload.approval_id), enabled: false })) });
  const pending = items.filter((item, index): item is ApprovalItem => (approvalAtItem(item, observed[index]?.data)?.state ?? 'pending') === 'pending');
  if (pending.length === 0) return null;
  const context: TimelineContext = { threadId, threadName: thread.name, detail: preferences.detail,
    layout: preferences.layout, setLayout: preferences.setLayout, meId,
    canInteract: holds(thread.access, 'thread.interact'), canManage: holds(thread.access, 'thread.manage'),
    live: socket.phase === 'ready' && fresh, readOnly: false, lit: null, selection: NOT_PICKING };
  return <TimelineContextValue.Provider value={context}><Docked items={pending} /></TimelineContextValue.Provider>;
}

/** A card with nothing of its own that scrolls (a command, a difference) may take about two fifths of the conversation area. */
const SHARE_OF_CONVERSATION = 0.4;
/** Where a card has no part of its own that scrolls (a command, a difference), it keeps this much, as it always did. */
const LEAST_ROOM_PX = 240;
/** Two lines of the card's text (`text-sm`, 1.25rem a line): the least its options or its plan's text are shrunk to. */
const TWO_LINES_PX = 40;
/** The conversation keeps this much (the `min-h-16` of its place) however much the card asks. */
const CONVERSATION_LEAST_PX = 64;

function Docked({ items }: { items: ApprovalItem[] }) {
  const { t } = useTranslation();
  const [chosen, setChosen] = useState<string | null>(null);
  const frame = useRef<HTMLElement>(null);
  const found = items.findIndex((item) => item.id === chosen);
  const index = found < 0 ? 0 : found;
  const item = items[index] ?? items[0];
  // The conversation keeps what the card does not take: the card's share is read from the room both have together.
  useEffect(() => {
    const card = frame.current;
    const area = card?.closest<HTMLElement>('[data-screen="thread"]')?.querySelector<HTMLElement>('[data-scroll-area]');
    if (card === null || area === null || area === undefined || typeof ResizeObserver === 'undefined') return;
    const fit = () => {
      // The dock above the composer holds the card and, around it, the strips and lines that stay whole: they are not the card's room.
      const dock = card.closest<HTMLElement>('[data-thread-dock] > div');
      const others = dock === null ? 0 : Math.max(0, dock.scrollHeight - card.offsetHeight);
      const room = area.clientHeight + (dock === null ? card.offsetHeight : dock.clientHeight) - others;
      if (room <= 0) return;
      // What scrolls inside the card (the questions, or a plan's text) gives way first: the card's own head and foot are what is left of it.
      const inside = card.querySelector<HTMLElement>('[data-approval-fields]') ?? card.querySelector<HTMLElement>('[data-approval-body]');
      const least = inside === null ? LEAST_ROOM_PX : card.offsetHeight - inside.offsetHeight + Math.min(TWO_LINES_PX, inside.scrollHeight);
      // Options and a plan's text take their whole height while the room above the composer has it, and give way down to two lines only where it is short.
      const wanted = inside === null ? Math.max(Math.round(room * SHARE_OF_CONVERSATION), least) : room;
      card.style.setProperty('--approval-max-height', `${Math.min(wanted, Math.max(room - CONVERSATION_LEAST_PX, least))}px`);
    };
    fit();
    const watch = new ResizeObserver(fit);
    watch.observe(area);
    watch.observe(card);
    const dock = card.closest<HTMLElement>('[data-thread-dock] > div');
    if (dock !== null) watch.observe(dock);
    return () => watch.disconnect();
  }, []);
  useEffect(() => {
    const screen = frame.current?.closest('[data-screen="thread"]');
    if (screen === null || screen === undefined) return;
    const show = (event: Event) => {
      const id = (event as CustomEvent<string>).detail;
      setChosen(id);
      requestAnimationFrame(() => frame.current?.querySelector<HTMLElement>(`[data-pinned-approval="${CSS.escape(id)}"]`)?.focus());
    };
    screen.addEventListener(SHOW_WAITING_APPROVAL, show);
    return () => screen.removeEventListener(SHOW_WAITING_APPROVAL, show);
  }, []);
  if (item === undefined) return null;
  const step = (by: number) => setChosen(items[(index + by + items.length) % items.length]?.id ?? null);
  const pager = items.length < 2 ? undefined : <span className="flex shrink-0 items-center gap-0.5" data-approval-pager>
    <IconButton size="sm" icon={<ChevronLeft aria-hidden />} label={t('approvals.previous')} onClick={() => step(-1)} />
    <span className="text-xs tabular-nums text-text-muted" aria-live="polite">{t('approvals.place', { at: index + 1, total: items.length })}</span>
    <IconButton size="sm" icon={<ChevronRight aria-hidden />} label={t('approvals.next')} onClick={() => step(1)} />
  </span>;
  return <section ref={frame} aria-label={t('thread.pinnedApprovals')} className="flex min-w-0 flex-col" data-pinned-approvals>
    <h2 className="sr-only">{t('approvals.barWaiting', { count: items.length })}</h2>
    <div key={item.id} tabIndex={-1} className="flex min-h-0 flex-col" data-pinned-approval={item.id}><ApprovalCard item={item} pinned {...(pager === undefined ? {} : { pager })} /></div>
  </section>;
}
