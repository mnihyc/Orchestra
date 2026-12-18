/** Which step a decided command or file approval belongs to.
 *
 * The program files a request beside the step it is about without a link between them, so the two are matched the way
 * the asker is found (`approvalAbout`): in one turn, the same command or a change of the same files. Each step takes at
 * most one request, the nearest of the turn in the order things were made. A request that no step is found for is not
 * carried: it stays a step of its own, so that no decision is ever lost from the conversation.
 */
import { approvalSnapshot } from '@/features/approvals/snapshot';
import type { Item } from '@/generated/api-types';
import type { ThreadView } from '@/realtime/stores/thread';
import { approvalAbout } from './subagents';

type ToolItem = Extract<Item, { kind: 'tool_call' }>;
type ApprovalItem = Extract<Item, { kind: 'approval' }>;

export interface StepApprovals {
  /** The step of each approval that is carried by one. */
  stepOf: ReadonlyMap<string, string>;
  /** The approval each step carries. */
  approvalOf: ReadonlyMap<string, ApprovalItem>;
}

const cache = new WeakMap<ReadonlyMap<string, Item>, StepApprovals>();

/** The decided approvals that a step of the same turn carries, by the id of the approval and by the id of the step. */
export function stepApprovals(view: Pick<ThreadView, 'items'>): StepApprovals {
  const held = cache.get(view.items);
  if (held !== undefined) return held;
  const steps = new Map<string, ToolItem[]>();
  const asked: ApprovalItem[] = [];
  for (const item of view.items.values()) {
    if (item.turn_id === null) continue;
    if (item.kind === 'tool_call' && (item.payload.tool.kind === 'command' || item.payload.tool.kind === 'file_change')) steps.set(item.turn_id, [...(steps.get(item.turn_id) ?? []), item]);
    else if (item.kind === 'approval' && item.status !== 'pending') asked.push(item);
  }
  const stepOf = new Map<string, string>();
  const approvalOf = new Map<string, ApprovalItem>();
  for (const item of asked.sort((a, b) => a.seq_created - b.seq_created)) {
    const approval = approvalSnapshot(item.payload.approval, item.payload.approval_id);
    if (approval?.kind !== 'harness' || item.turn_id === null) continue;
    let best: ToolItem | null = null;
    for (const step of steps.get(item.turn_id) ?? []) {
      if (approvalOf.has(step.id) || !approvalAbout(approval.request, step)) continue;
      if (best === null || Math.abs(step.seq_created - item.seq_created) < Math.abs(best.seq_created - item.seq_created)) best = step;
    }
    if (best === null) continue;
    stepOf.set(item.id, best.id);
    approvalOf.set(best.id, item);
  }
  const made = { stepOf, approvalOf };
  cache.set(view.items, made);
  return made;
}

/**
 * How long a step ran, as its own time: from its start, or from the moment its request was decided where that came later (the wait is told once, by the turn's
 * "Waited … for approvals"), to its end, or to `now` while it runs. `null` where the step has not ended and no clock is asked for.
 */
export function stepRunMs(step: ToolItem, decided: ApprovalItem | undefined, now: number | null): number | null {
  const started = Date.parse(step.payload.started_at);
  const end = now ?? (step.payload.duration_ms === null ? Number.NaN : started + step.payload.duration_ms);
  if (!Number.isFinite(started) || !Number.isFinite(end)) return step.payload.duration_ms;
  const approval = decided === undefined ? undefined : approvalSnapshot(decided.payload.approval, decided.payload.approval_id);
  const answered = approval?.decided_at === null || approval?.decided_at === undefined ? Number.NaN : Date.parse(approval.decided_at);
  const from = Number.isFinite(answered) ? Math.min(Math.max(started, answered), Math.max(started, end)) : started;
  return Math.max(0, end - from);
}

/** Whether a request about this step, in its turn, still waits for a person: the step has not begun. */
export function stepAsks(view: Pick<ThreadView, 'items'>, step: ToolItem): boolean {
  for (const item of view.items.values()) {
    if (item.kind !== 'approval' || item.status !== 'pending' || item.turn_id !== step.turn_id) continue;
    const approval = approvalSnapshot(item.payload.approval, item.payload.approval_id);
    if (approval?.kind === 'harness' && approvalAbout(approval.request, step)) return true;
  }
  return false;
}
