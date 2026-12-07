/**
 * A reader's place in a conversation: one authorized item and an offset, never content. It belongs to one browser tab of the
 * workbench (session storage: a reload keeps it, a second tab or window of the same thread never sees it) and is written only
 * by that reader's own scrolling. A reader who is at the end has no kept place: the thread opens at its end and follows.
 */
import { useWorkbench } from '@/features/workbench/store';
import type { ThreadReadRef } from '@/realtime/threadScope';
import type { VirtualListPosition } from '@/ui/VirtualList';

export interface TimelinePosition extends VirtualListPosition { item: string | null }
const keyOf = (read: ThreadReadRef, selection: string | null) =>
  `orch.${useWorkbench.getState().userId ?? ''}.timeline-position.${JSON.stringify([read.key.owner, read.threadId, selection])}`;
const held = new Map<string, TimelinePosition>();
function store(): Storage | null { try { return sessionStorage; } catch { return null; } }
function valid(value: unknown): TimelinePosition | null {
  if (typeof value !== 'object' || value === null || !('version' in value) || value.version !== 1 || !('key' in value) || !('item' in value)
    || !(value.key === null || typeof value.key === 'string') || !(value.item === null || typeof value.item === 'string')
    || !('offset' in value) || typeof value.offset !== 'number' || !Number.isFinite(value.offset) || value.offset < 0
    || !('atEnd' in value) || typeof value.atEnd !== 'boolean') return null;
  return { key: value.key, item: value.item, offset: value.offset, atEnd: value.atEnd };
}
export function readTimelinePosition(read: ThreadReadRef, selection: string | null): TimelinePosition | null {
  if (read.key.kind !== 'result') return null;
  const key = keyOf(read, selection);
  const memory = held.get(key);
  if (memory !== undefined) return memory;
  try { const raw = store()?.getItem(key); return raw === null || raw === undefined ? null : valid(JSON.parse(raw)); } catch { return null; }
}
export function keepTimelinePosition(read: ThreadReadRef, selection: string | null, position: TimelinePosition): void {
  if (read.key.kind !== 'result') return;
  const key = keyOf(read, selection);
  // At the end there is nothing to keep: the thread opens there and follows.
  if (position.atEnd) { held.delete(key); try { store()?.removeItem(key); } catch { /* the place is only a convenience */ } return; }
  held.set(key, position);
  try { store()?.setItem(key, JSON.stringify({ version: 1, ...position })); } catch { /* the place is only a convenience */ }
}
