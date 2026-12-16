/** A run: the turn that somebody started (a person, a schedule, another thread), together with every later turn of the same
 * thread that began only because background work of that run finished (a woken turn), up to the next turn somebody started.
 *
 * Which turn was woken is recorded by the thread itself: the marker of a wake that was admitted carries the continuation input
 * and stands in the turn it started. This is the one place that says what a run is; the conversation (its work line and its
 * end card), the Changes of the thread, the head and a sub-agent's view all take their grouping from here, none by a rule of its own.
 */
import type { Item, Turn } from '@/generated/api-types';
import type { ThreadView } from '@/realtime/stores/thread';

export interface Run {
  /** The first turn's id: the run's name wherever one is needed. */
  id: string;
  /** Its turns in the order they ran: the one somebody started first, then every turn that background work woke. */
  turnIds: readonly string[];
  /** For each woken turn, the item of the marker that tells what woke it; absent where its marker is not held. */
  wakes: ReadonlyMap<string, string | null>;
}

export interface Runs {
  runs: readonly Run[];
  of: ReadonlyMap<string, Run>;
}

type WakeMarker = Extract<Item, { kind: 'marker' }>;

function wakeMarker(item: Item | undefined): WakeMarker | null {
  return item?.kind === 'marker' && item.payload.marker === 'background_wake' && item.payload.data.admitted ? item : null;
}

/** The turns that background work woke, each with the marker that says so (null where only its input is known to be a wake's). */
export function wokenTurns(view: Pick<ThreadView, 'items' | 'turns'>): ReadonlyMap<string, string | null> {
  const woken = new Map<string, string | null>();
  const byInput = new Map<string, string>();
  for (const item of view.items.values()) {
    const marker = wakeMarker(item);
    if (marker?.payload.marker !== 'background_wake') continue;
    if (marker.turn_id !== null && view.turns.has(marker.turn_id)) woken.set(marker.turn_id, marker.id);
    else byInput.set(marker.payload.data.input_id, marker.id);
  }
  if (byInput.size > 0) for (const turn of view.turns.values()) {
    const found = byInput.get(turn.input_id);
    if (found !== undefined && !woken.has(turn.id)) woken.set(turn.id, found);
  }
  return woken;
}

/** The runs of a thread's turns, in order. A woken turn with no turn before it in the held window starts a run of its own. */
export function buildRuns(view: Pick<ThreadView, 'items' | 'turns'>): Runs {
  const turns: Turn[] = [...view.turns.values()].sort((a, b) => a.ordinal - b.ordinal);
  // Nothing can have woken a thread's only turn: its items need not be read.
  const woken = turns.length < 2 ? new Map<string, string | null>() : wokenTurns(view);
  const runs: { id: string; turnIds: string[]; wakes: Map<string, string | null> }[] = [];
  const of = new Map<string, Run>();
  for (const turn of turns) {
    let current = runs.at(-1);
    if (current === undefined || !woken.has(turn.id)) {
      current = { id: turn.id, turnIds: [], wakes: new Map() };
      runs.push(current);
    } else current.wakes.set(turn.id, woken.get(turn.id) ?? null);
    current.turnIds.push(turn.id);
    of.set(turn.id, current);
  }
  return { runs, of };
}

/** The run a turn belongs to, as turn ids: just the turn where it is alone. */
export function runTurnIds(runs: Runs, turnId: string): readonly string[] {
  return runs.of.get(turnId)?.turnIds ?? [turnId];
}
