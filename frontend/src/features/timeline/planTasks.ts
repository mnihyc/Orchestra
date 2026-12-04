/** A plan row and the status line count the tasks of its own turn: those made or changed in it, and those still open from before. */
import type { Item, PlanStep } from '@/generated/api-types';
import type { ThreadView } from '@/realtime/stores/thread';

type PlanItem = Extract<Item, { kind: 'plan' }>;

/** The plan as it stood before this item's turn: the newest plan row of an earlier turn, or none. */
export function planBefore(view: Pick<ThreadView, 'order' | 'items'>, item: PlanItem): readonly PlanStep[] | null {
  const at = view.order.indexOf(item.id);
  for (let index = (at === -1 ? view.order.length : at) - 1; index >= 0; index -= 1) {
    const other = view.items.get(view.order[index] ?? '');
    if (other?.kind === 'plan' && other.turn_id !== item.turn_id) return other.payload.steps;
  }
  return null;
}

/** Tasks that were already done when the turn began (same words, done before) are the earlier turn's: they are not listed or counted. */
export function turnTasks(steps: readonly PlanStep[], before: readonly PlanStep[] | null): readonly PlanStep[] {
  if (before === null) return steps;
  const done = new Map<string, number>();
  for (const step of before) if (step.status === 'completed') done.set(step.text, (done.get(step.text) ?? 0) + 1);
  return steps.filter((step) => {
    const held = done.get(step.text) ?? 0;
    if (step.status !== 'completed' || held === 0) return true;
    done.set(step.text, held - 1);
    return false;
  });
}
