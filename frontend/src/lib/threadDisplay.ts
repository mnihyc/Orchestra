/** Orders server-computed thread icons across the existing work and personal feeds. */
import type { ThreadDisplay, ThreadDisplayState, TreeNode } from '@/generated/api-types';

/** Contained work uses the same priority on every place; idle and archived add no mark. */
export const THREAD_URGENCY = ['waiting_approval', 'blocked', 'failed', 'running', 'queued', 'held', 'finished'] as const satisfies readonly ThreadDisplayState[];

export type ThreadUrgencyState = (typeof THREAD_URGENCY)[number];

const URGENT: ReadonlySet<ThreadDisplayState | null | undefined> = new Set(THREAD_URGENCY);

/** Quiet and archived states contribute no work mark to a place. Asked of every row of a tree for each change of it: it makes nothing for any. */
export function isThreadUrgency(state: ThreadDisplayState | null | undefined): state is ThreadUrgencyState {
  return URGENT.has(state);
}

const STATES: readonly ThreadDisplayState[] = ['waiting_approval', 'blocked', 'failed', 'running', 'queued', 'held', 'finished', 'idle', 'archived'];

function isRecoveryDisplay(value: unknown): boolean {
  if (value === undefined || value === null) return true;
  if (typeof value !== 'object') return false;
  const row = value as Record<string, unknown>;
  const nonnegative = (value: unknown) => typeof value === 'number' && Number.isSafeInteger(value) && value >= 0;
  return typeof row.rule_id === 'string' && typeof row.continuing === 'boolean'
    && nonnegative(row.attempt)
    && ['attempts', 'count', 'window_secs'].every((key) => row[key] === null || nonnegative(row[key]))
    && (row.due_at === null || typeof row.due_at === 'string' && Number.isFinite(Date.parse(row.due_at)))
    && (row.step === null || typeof row.step === 'string' && ['retry', 'continue', 'failover', 'wait'].includes(row.step))
    && typeof row.failure_kind === 'string' && ['provider_busy', 'rate_limited', 'overloaded', 'stream_interrupted', 'provider_unreachable', 'model_refused', 'model_unavailable', 'access', 'provider_exhausted', 'provider_unauthorized', 'context_overflow', 'harness_error', 'session_lost', 'any'].includes(row.failure_kind)
    && (row.stop_reason === null || typeof row.stop_reason === 'string' && ['repeat_limit', 'history_changed', 'author_missing', 'author_lacks_interact', 'author_lacks_use', 'switch_failed', 'switch_blocked', 'stopped_by_person', 'candidate_not_allowed', 'embedding_identity', 'origin_missing', 'rule_unavailable', 'rules_changed', 'auto_disabled', 'repeat_limit_changed', 'service_precondition', 'delay_unrepresentable', 'candidate_parameters', 'candidate_unavailable', 'origin_authority', 'machine_offline'].includes(row.stop_reason));
}

export function isThreadDisplay(value: unknown): value is ThreadDisplay {
  if (typeof value !== 'object' || value === null) return false;
  const row = value as Record<string, unknown>;
  return STATES.some((state) => state === row.state)
    && ['seq', 'read_seq', 'queued_inputs', 'held_inputs', 'waiting_inputs'].every((field) => typeof row[field] === 'number' && Number.isSafeInteger(row[field]) && row[field] >= 0)
    && typeof row.waiting_for_answer === 'boolean'
    && (row.blocked_reason === null || typeof row.blocked_reason === 'string')
    && (row.finished_at === null || typeof row.finished_at === 'string')
    && isRecoveryDisplay(row.recovery);
}

/** A delayed work frame cannot put back a finished check that the personal feed already cleared. */
export function currentThreadDisplay(incoming: ThreadDisplay | undefined, held: ThreadDisplay | undefined): ThreadDisplay | undefined {
  if (incoming === undefined) return held;
  if (held === undefined || incoming.seq > held.seq || incoming.seq === held.seq && incoming.read_seq >= held.read_seq) return incoming;
  return held;
}

const contained = new WeakMap<ReadonlyMap<string, TreeNode>, ReadonlyMap<string, ThreadUrgencyState>>();

/** Held browser rows may predate the server's display metadata. */
function cachedDisplay(thread: { display?: ThreadDisplay | null } | null | undefined): ThreadDisplay | null | undefined {
  return thread?.display;
}

/** Fold authorized thread presentations up their actual parent chain once per held tree. */
export function containedThreadStates(rows: ReadonlyMap<string, TreeNode>): ReadonlyMap<string, ThreadUrgencyState> {
  const held = contained.get(rows);
  if (held !== undefined) return held;
  const states = new Map<string, ThreadUrgencyState>();
  const mark=(id:string|null,state:ThreadUrgencyState)=>{
    const rank=THREAD_URGENCY.indexOf(state);
    for(;id!==null;id=rows.get(id)?.parent_id??null) {
      const before=states.get(id);
      if(before!==undefined&&THREAD_URGENCY.indexOf(before)<=rank)break;
      states.set(id,state);
    }
  };
  // `forEach` makes no pair and no iterator for any of the rows: asked again for each change of a tree of thousands of rows, it is the
  // part of a change that grows with the tree, and it leaves nothing behind for each row.
  rows.forEach((row)=>{
    if(row.deleted||row.archived)return;
    const folded=row.folded?.urgency;
    if(isThreadUrgency(folded))mark(row.id,folded);
    const state=cachedDisplay(row.thread)?.state;
    if(isThreadUrgency(state))mark(row.parent_id,state);
  });
  contained.set(rows,states);
  return states;
}
