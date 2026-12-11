/** A turn's working time excludes the human waits recorded by its live feed. */
import type { Turn } from '@/generated/api-types';

// Old retained records have no wait counters. Their missing fields mean zero known waiting time.
type Timing = Pick<Turn, 'started_at' | 'completed_at'> & Partial<Pick<Turn, 'waiting_since' | 'waited_ms' | 'offline_episode'>>;

/** The current human wait freezes the clock; completed waits are deducted once by the server. */
export function turnActiveMs(turn: Timing, now: number): number | null {
  if (turn.started_at === null) return null;
  // An open outage of the machine stops the clock as a human wait does; the server adds its seconds to `waited_ms` when the machine returns.
  const away = turn.offline_episode?.closed_at === null ? turn.offline_episode.began_at : null;
  const end = turn.completed_at ?? turn.waiting_since ?? away;
  return Math.max(0, (end === null ? now : Date.parse(end)) - Date.parse(turn.started_at) - (turn.waited_ms ?? 0));
}

/** Whether the server has an open human-wait interval for this turn. */
export function turnWaiting(turn: Pick<Timing, 'waiting_since'>): boolean {
  return Boolean(turn.waiting_since);
}

/**
 * The one clock of the status line while a turn is at it: how long the agent has worked since the turn started, and, while the
 * turn waits for a person, how long the oldest waiting request has waited. Both come from times the server holds, so the clock
 * reads the same after the page is opened again.
 */
export function turnClockMs(turn: Timing, now: number): number | null {
  const since = turn.waiting_since ?? turn.started_at;
  return since === null ? null : Math.max(0, now - Date.parse(since));
}
