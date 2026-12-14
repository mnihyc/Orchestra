/** What a change far away asks of the tree's writer: hundreds of windows that hold what they held write nothing. */
import { afterEach, expect, it } from 'vitest';
import type { TreeNode } from '@/generated/api-types';
import { treeWriter, useTreeStore } from '@/realtime/stores/tree';
import { display } from '../doubles/thread-display';
import { treeNode } from '../doubles/tree-node';

const folded = (urgency: 'running' | null): NonNullable<TreeNode['folded']> => ({ has_children: true, waiting: 0, unread: false, mentions: 0, urgency });
const thread = (state: 'idle' | 'running', seq: number): NonNullable<TreeNode['thread']> => ({
  state, blocked_reason: null, pending_approvals: 0, activity_seq: seq, last_activity_at: '2026-10-11T11:00:00.000Z', display: display(state, { seq }),
  attention: { uncommitted: null, unpushed: null, failed: false, as_of: null, stale: false, reason: null },
});
const TOPICS = Array.from({ length: 30 }, (_, at) => at);
/** The rows as one frame of the line brings them: every window is parsed anew, so no row is the object it was. */
function frame(running: number | null, seq: number): { parent: string; rows: TreeNode[]; ancestors: TreeNode[]; seq: number }[] {
  const org = treeNode({ id: 'org', kind: 'org', parent_id: null, tree_seq: seq, folded: folded(running === null ? null : 'running') });
  const project = treeNode({ id: 'project', kind: 'project', parent_id: 'org', tree_seq: seq, folded: folded(running === null ? null : 'running') });
  const topics = TOPICS.map((at) => treeNode({ id: `topic-${at}`, kind: 'topic', parent_id: 'project', tree_seq: running === at ? seq : 1, folded: folded(running === at ? 'running' : null), topic: { status: 'open', tag_ids: [] } }));
  const threads = TOPICS.map((at) => treeNode({ id: `thread-${at}`, kind: 'thread', parent_id: `topic-${at}`, tree_seq: running === at ? seq : 1, thread: thread(running === at ? 'running' : 'idle', running === at ? seq : 1) }));
  return structuredClone([
    { parent: 'org', rows: [project], ancestors: [org], seq },
    { parent: 'project', rows: topics, ancestors: [org, project], seq },
    ...TOPICS.map((at) => ({ parent: `topic-${at}`, rows: [threads[at]!], ancestors: [org, project, topics[at]!], seq })),
  ]);
}
const held = () => useTreeStore.getState().byOrg.get('org')!;
afterEach(() => treeWriter.clear());

it('windows that hold what they held write nothing: the tree is the one it was', () => {
  treeWriter.branches('org', frame(null, 1));
  const before = held();
  treeWriter.branches('org', frame(null, 1));
  expect(held().nodes).toBe(before.nodes);
  expect(held().branches).toBe(before.branches);
  expect(held().hidden).toBe(before.hidden);
  expect(held().shape).toBe(before.shape);
});

it('a change far below changes the rows it touches and leaves the levels and the structure as they were', () => {
  treeWriter.branches('org', frame(null, 1));
  const before = held();
  treeWriter.branches('org', frame(7, 2));
  expect(held().nodes).not.toBe(before.nodes);
  expect(held().nodes.get('thread-7')?.thread?.state).toBe('running');
  expect(held().nodes.get('thread-8')).toBe(before.nodes.get('thread-8'));
  expect(held().nodes.get('project')?.folded?.urgency).toBe('running');
  expect(held().branches).toBe(before.branches);
  expect(held().shape).toBe(before.shape);
});

it('a place that a window carries above its rows does not replace the row its own parent holds, at the same sequence', () => {
  const direct = treeNode({ id: 'project', kind: 'project', parent_id: 'org', name: 'Held by its parent', tree_seq: 5 });
  const org = treeNode({ id: 'org', kind: 'org', parent_id: null });
  const topic = treeNode({ id: 'topic', kind: 'topic', parent_id: 'project', tree_seq: 5 });
  treeWriter.branches('org', [{ parent: 'org', rows: [direct], seq: 5, ancestors: [org] }]);
  treeWriter.branches('org', [{ parent: 'project', rows: [topic], seq: 5, ancestors: [org, { ...direct, name: 'Said by a window below' }] }]);
  expect(held().nodes.get('project')?.name).toBe('Held by its parent');
});

it('a place a search window holds directly is not replaced by another window at the same sequence either', () => {
  const org = treeNode({ id: 'org', kind: 'org', parent_id: null });
  const found = treeNode({ id: 'deep', kind: 'topic', parent_id: 'project', name: 'Found by a search', tree_seq: 5 });
  treeWriter.branches('org', [{ parent: 'org', rows: [], seq: 5, ancestors: [org] }, { parent: 'search:deep', rows: [found], seq: 5, ancestors: [org] }]);
  treeWriter.branches('org', [{ parent: 'other', rows: [], seq: 5, ancestors: [org, { ...found, name: 'Said by another window' }] }]);
  expect(held().nodes.get('deep')?.name).toBe('Found by a search');
});
