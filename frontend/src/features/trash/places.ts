/** Places (projects, folders, topics, threads, orgs) to their parent's trash, and the Undo of exactly that act.
 *
 * Each place is deleted by its own request, one after another, without a plan read first: the server checks the
 * person's right and the place as it is now, settles its work and keeps it with everything in it until its retention
 * ends. The deletion group a request answers with is what its Undo names, so Undo brings back only what this act
 * deleted, as each thing stood (archived or not), and leaves anything deleted earlier in the trash. Each request goes
 * on at its answer: the line says what was done then, and the lists it changed are read again after it.
 */
import { ReceiptAcknowledged } from '@/api/client';
import { deleteNode, fetchTreePage, nodeKey, restoreNode } from '@/api/nodes';
import type { Node } from '@/generated/api-types';
import { queryClient } from '@/api/query';
import type { PlaceRef, SubtreeCounts } from '@/features/navigation/places';
import type { NodeDeleted } from '@/generated/api-types';
import { newActKey } from '@/lib/requests';

import type { Refusal, UndoResult } from './tip';
import { eachInTurn, type TrashResult } from './trash';

/** Deletes each place in turn; a refusal is kept with its place and the rest go on. */
export function trashPlaces(places: readonly PlaceRef[]): Promise<TrashResult<PlaceRef, NodeDeleted>> {
  return eachInTurn(places, async (place) => {
    try {
      return await deleteNode(place.id, {}, newActKey(), { answerFirst: true });
    } catch (error) {
      // A bounded receipt is a done deletion whose group this reader is not told: it is moved, without an Undo here.
      if (error instanceof ReceiptAcknowledged) return { deletion_id: null };
      throw error;
    }
  });
}

/** Brings back what one act deleted, the last first; each that cannot come back is named with why. */
export async function restorePlaces(done: TrashResult<PlaceRef, NodeDeleted>['done'], reason: (error: unknown) => string): Promise<UndoResult> {
  const restored: string[] = [];
  const refused: Refusal[] = [];
  for (const { item, receipt } of [...done].reverse()) {
    if (receipt.deletion_id === null) continue;
    try {
      await restoreNode(item.id, receipt.deletion_id, newActKey(), { answerFirst: true });
      restored.push(item.name);
    } catch (error) {
      if (error instanceof ReceiptAcknowledged) restored.push(item.name);
      else refused.push({ name: item.name, reason: reason(error) });
    }
  }
  return { restored: restored.reverse(), refused };
}

/** The running threads a deletion of these places stops: those in them and the threads among them that run. */
export function runningIn(places: readonly PlaceRef[], countsOf: (id: string) => SubtreeCounts | null, runs: (id: string) => boolean): number {
  return places.reduce((total, place) => total + (countsOf(place.id)?.running ?? 0) + (place.kind === 'thread' && runs(place.id) ? 1 : 0), 0);
}

/** Pages of the threads below a place read to count those running: the bound the Export dialog puts on its documents. */
const RUNNING_PAGES_MAX = 10;

/**
 * The threads running at or below a place, from the server's own list of what lies below it (the left bar holds only the
 * branches it has open). `null` when it could not be read, so that the caller falls back on what it holds.
 */
export async function runningBelow(place: Pick<PlaceRef, 'id'>): Promise<number | null> {
  try {
    // The place's own screen holds its node; where none does, the caller's held tree stands.
    const node = queryClient.getQueryData<Node>(nodeKey(place.id));
    if (node === undefined) return null;
    let running = 0;
    let cursor: string | undefined;
    for (let page = 0; page < RUNNING_PAGES_MAX; page += 1) {
      const answer = await fetchTreePage(node.org_id, { below_id: place.id, kind: 'thread', limit: 200, ...(cursor === undefined ? {} : { cursor }) });
      running += answer.nodes.filter((row) => row.thread?.state === 'running' || row.thread?.state === 'starting').length;
      if (answer.next_cursor === null || answer.next_cursor === undefined) break;
      cursor = answer.next_cursor;
    }
    return running;
  } catch {
    return null;
  }
}
