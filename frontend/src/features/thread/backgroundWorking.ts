/** A thread whose turn has ended while its background agents or commands still run is working, not idle.
 *
 * The server's presentation of a thread says "idle" between the turn that started background work and the turns that work
 * wakes, since no turn runs. Nothing on the page may read that as "nothing is going on": this is the one place that says a thread
 * is working in the background, from the work the page already lists (`thread.background`) and the turns it holds. The head's
 * state, the line of the dock, the tab and the row of the left bar all take it from here.
 * Missing from the server: a `working_in_background` fact (count and since) on the thread's display, so that a row of a thread
 * that is not open says it too; until then only a thread whose page is held shows it.
 */
import { useEffect, useId, useMemo } from 'react';
import { create } from 'zustand';
import type { ThreadDisplay } from '@/generated/api-types';
import { runningTurn, useThreadPart, type ThreadView } from '@/realtime/stores/thread';

export interface BackgroundWorking {
  subagents: number;
  commands: number;
  /** When the earliest of the running work began, in milliseconds; null where no step says. */
  since: number | null;
}

const AT_REST = new Set(['idle', 'finished']);

/**
 * Whether sub-agents of the thread still run while no turn does: the run it belongs to is not over. A sub-agent always ends; a
 * background command may never (a dev server, a watcher), so commands alone leave the thread at rest.
 */
export function hasBackgroundWork(view: ThreadView): boolean {
  const thread = view.thread;
  return thread !== null && view.closed === null && runningTurn(view) === null && (thread.background?.tasks ?? []).some((task) => task.state === 'running' && task.kind === 'subagent');
}

/** The thread is working in the background only while sub-agents run (and no turn does). */
export function backgroundWorkingKey(view: ThreadView): string {
  const key = backgroundActivityKey(view);
  return key.startsWith('0|') ? '' : key;
}

/** `subagents|commands|since` of every running background task (agents or commands), or empty: a string, so that the page reads it without a new object at each change. */
export function backgroundActivityKey(view: ThreadView): string {
  const thread = view.thread;
  if (thread === null || view.closed !== null || runningTurn(view) !== null || thread.archived) return '';
  // An older row may not carry its display yet: its own state stands in.
  const state = (thread as { display?: ThreadDisplay | null }).display?.state ?? thread.state;
  if (!AT_REST.has(state)) return '';
  let subagents = 0, commands = 0, since = Number.POSITIVE_INFINITY;
  for (const task of thread.background?.tasks ?? []) {
    if (task.state !== 'running') continue;
    if (task.kind === 'subagent') subagents += 1; else commands += 1;
    const item = view.items.get(task.item_id);
    const began = item?.kind === 'tool_call' ? Date.parse(item.payload.started_at) : Number.NaN;
    if (!Number.isNaN(began)) since = Math.min(since, began);
  }
  return subagents + commands === 0 ? '' : `${subagents}|${commands}|${Number.isFinite(since) ? since : ''}`;
}

export function useBackgroundWorking(threadId: string): BackgroundWorking | null {
  return useParsed(useThreadPart(threadId, backgroundWorkingKey));
}

/** Everything that runs in the background, commands alone included: what the line above the composer names. */
export function useBackgroundActivity(threadId: string): BackgroundWorking | null {
  return useParsed(useThreadPart(threadId, backgroundActivityKey));
}

function useParsed(key: string): BackgroundWorking | null {
  return useMemo(() => {
    if (key === '') return null;
    const [subagents = '0', commands = '0', since = ''] = key.split('|');
    return { subagents: Number(subagents), commands: Number(commands), since: since === '' ? null : Number(since) };
  }, [key]);
}

/**
 * What the open pages say, for the rows and tabs that stand outside them: a page reads its thread in a window of its own, which the
 * left bar's row and the tab's icon do not share. The open page publishes the thread's background work here and withdraws it when it closes.
 */
const published = create<{ byOwner: ReadonlyMap<string, { threadId: string; working: BackgroundWorking }> }>(() => ({ byOwner: new Map() }));

export function usePublishBackgroundWorking(threadId: string): void {
  const working = useBackgroundWorking(threadId);
  const owner = useId();
  useEffect(() => {
    published.setState((state) => {
      const next = new Map(state.byOwner);
      if (working === null) next.delete(owner); else next.set(owner, { threadId, working });
      return { byOwner: next };
    });
  }, [owner, threadId, working]);
  useEffect(() => () => published.setState((state) => {
    const next = new Map(state.byOwner);
    next.delete(owner);
    return { byOwner: next };
  }), [owner]);
}

/** The background work an open page of this thread reports, for a surface outside the page. */
export function usePublishedBackgroundWorking(threadId: string): BackgroundWorking | null {
  return published((state) => { for (const entry of state.byOwner.values()) if (entry.threadId === threadId) return entry.working; return null; });
}

/** The display a surface draws for a thread: running where it works in the background, as it was told otherwise. */
export function withBackgroundWork(display: ThreadDisplay | null | undefined, working: BackgroundWorking | null): ThreadDisplay | null | undefined {
  return display === null || display === undefined || working === null || !AT_REST.has(display.state) ? display : { ...display, state: 'running' };
}
