/** Whether the machine of a thread's environment is away, and since when, read from what the thread's own feed carries.
 *
 * The server gives a thread its next number whenever its environment moves between running and offline, so the page
 * reads the environment's standing from the thread itself: no request of its own, none per row. A running turn that the
 * engine has marked offline also says so (its recorded episode gives the time).
 */
import { useEffect, useId, useState } from 'react';
import { create } from 'zustand';

import type { Thread, ThreadDisplay, Turn } from '@/generated/api-types';
import { runningTurn, useThreadPart } from '@/realtime/stores/thread';

/** The machine of the thread's environment is not reachable. */
export function machineAway(thread: Thread | null): boolean {
  if (thread === null) return false;
  return thread.environment?.status === 'offline' || thread.state === 'blocked' && thread.blocked?.reason === 'agent_offline';
}

/** A turn is under way: the thread's own words about the wait replace "Writing the answer" while it is. */
export function turnLive(turn: Turn | null): boolean {
  return turn !== null && (turn.state === 'running' || turn.state === 'starting');
}

/** When the open outage of this turn began, as the server recorded it. */
export function recordedAwaySince(turn: Turn | null): string | null {
  const episode = turn?.offline_episode;
  return episode?.closed_at === null ? episode.began_at : null;
}

/** When the open outage began: as the server recorded it, else when the page learned of it (`now` is the page's clock, read as it ticks). */
export function useAwaySince(threadId: string, away: boolean, now: number): number | null {
  const turn = useThreadPart(threadId, runningTurn);
  const recorded = recordedAwaySince(turn);
  const [seen, setSeen] = useState<number | null>(null);
  // Adjusted while rendering, as React asks for a value that follows others.
  if (away && seen === null) setSeen(now);
  else if (!away && seen !== null) setSeen(null);
  return recorded !== null ? Date.parse(recorded) : away ? seen : null;
}

/** The thread's machine came back after the page had said it was away: said once, until the next act (a turn begun, a message sent). */
export function useMachineBack(thread: Thread | null): boolean {
  const away = machineAway(thread);
  const turn = thread?.current_turn_id ?? null;
  const inputs = thread?.pending_inputs ?? 0;
  const [held, setHeld] = useState<{ away: boolean; back: { turn: string | null; inputs: number } | null }>({ away, back: null });
  if (held.away !== away) setHeld({ away, back: held.away && !away ? { turn, inputs } : null });
  else if (held.back !== null && (held.back.turn !== turn || inputs > held.back.inputs)) setHeld({ away, back: null });
  return held.back !== null;
}

/**
 * What the open page says for the rows and tabs that stand outside it, as the background work does: a thread whose turn waits
 * for its machine is drawn with the waiting mark in the left bar and on its tab, where the page is open and so can know it.
 */
const published = create<{ byOwner: ReadonlyMap<string, string> }>(() => ({ byOwner: new Map() }));

/** The open page of a thread publishes that its machine is away under a turn, and withdraws it when it is back or the page closes. */
export function usePublishMachineAway(threadId: string, away: boolean): void {
  const owner = useId();
  useEffect(() => {
    published.setState((state) => {
      const next = new Map(state.byOwner);
      if (away) next.set(owner, threadId); else next.delete(owner);
      return { byOwner: next };
    });
  }, [owner, threadId, away]);
  useEffect(() => () => published.setState((state) => {
    const next = new Map(state.byOwner);
    next.delete(owner);
    return { byOwner: next };
  }), [owner]);
}

export function usePublishedMachineAway(threadId: string): boolean {
  return published((state) => { for (const id of state.byOwner.values()) if (id === threadId) return true; return false; });
}

/** The display a surface draws for a thread that works while its machine is away: blocked, the mark of a turn that waits. */
export function withMachineAway(display: ThreadDisplay | null | undefined, away: boolean): ThreadDisplay | null | undefined {
  return display === null || display === undefined || !away || display.state !== 'running' ? display : { ...display, state: 'blocked' };
}
