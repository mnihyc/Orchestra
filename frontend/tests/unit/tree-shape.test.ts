/** The tree's structure is one identity: a thread's state changing far away leaves it, a change of what a layout reads replaces it. */
import { afterEach, expect, it } from 'vitest';
import type { TreeNode } from '@/generated/api-types';
import { treeWriter, useTreeStore } from '@/realtime/stores/tree';
import { display } from '../doubles/thread-display';
import { treeNode } from '../doubles/tree-node';

const folded = (more: Partial<NonNullable<TreeNode['folded']>> = {}): NonNullable<TreeNode['folded']> => ({ has_children: true, waiting: 0, unread: false, mentions: 0, urgency: null, ...more });
const thread = (state: 'idle' | 'running', seq: number): NonNullable<TreeNode['thread']> => ({
  state, blocked_reason: null, pending_approvals: 0, activity_seq: seq, last_activity_at: '2026-10-11T11:00:00.000Z', display: display(state, { seq }),
  attention: { uncommitted: null, unpushed: null, failed: false, as_of: null, stale: false, reason: null },
});
const org = (more: Partial<TreeNode> = {}) => ({ ...treeNode({ id: 'org', kind: 'org', parent_id: null, folded: folded() }), ...more });
const project = (more: Partial<TreeNode> = {}) => ({ ...treeNode({ id: 'project', kind: 'project', parent_id: 'org', folded: folded() }), ...more });
const topic = (more: Partial<TreeNode> = {}) => ({ ...treeNode({ id: 'topic', kind: 'topic', parent_id: 'project', folded: folded(), topic: { status: 'open', tag_ids: [] } }), ...more });
const leaf = (more: Partial<TreeNode> = {}) => ({ ...treeNode({ id: 'leaf', kind: 'thread', parent_id: 'topic', thread: thread('idle', 1) }), ...more });

const held = () => useTreeStore.getState().byOrg.get('org')!;
/** The levels of a small tree, each as the live feed writes it. */
function write(rows: { org?: TreeNode; project?: TreeNode; topic?: TreeNode; leaf?: TreeNode } = {}, seq = 1): void {
  const [o, p, t, l] = [rows.org ?? org(), rows.project ?? project(), rows.topic ?? topic(), rows.leaf ?? leaf()];
  treeWriter.branches('org', [
    { parent: 'org', rows: [p], seq, ancestors: [o] },
    { parent: 'project', rows: [t], seq, ancestors: [] },
    { parent: 'topic', rows: [l], seq, ancestors: [] },
  ]);
}
afterEach(() => treeWriter.clear());

it('a thread that changes its state, and the places that carry what it does, leave the structure as it was', () => {
  write();
  const before = held().shape;
  expect(before).toBeDefined();
  write({
    org: org({ tree_seq: 2, folded: folded({ urgency: 'running', unread: true, waiting: 1 }) }),
    project: project({ tree_seq: 2, folded: folded({ urgency: 'running' }), activity_at: '2026-10-11T12:00:00.000Z' }),
    topic: topic({ tree_seq: 2, folded: folded({ urgency: 'running' }) }),
    leaf: leaf({ tree_seq: 2, thread: thread('running', 2) }),
  }, 2);
  expect(held().nodes.get('leaf')?.thread?.state).toBe('running');
  expect(held().shape).toBe(before);
});

it('a thread whose personal icon changes leaves the structure as it was', () => {
  write();
  const before = held().shape;
  treeWriter.display('leaf', display('blocked', { seq: 5 }));
  expect(held().nodes.get('leaf')?.thread?.display.state).toBe('blocked');
  expect(held().shape).toBe(before);
});

it.each<[string, Partial<TreeNode>, 'leaf' | 'topic' | 'project']>([
  ['a rename', { name: 'Renamed' }, 'topic'],
  ['an archived thing', { archived: true }, 'topic'],
  ['a deletion', { deleted: true }, 'leaf'],
  ['a colour', { color: 3 }, 'project'],
  ['a document counted', { docs: 2, docs_seq: 4 }, 'topic'],
  ['a topic marked done', { topic: { status: 'done', tag_ids: [] } }, 'topic'],
  ['a place that gains children', { folded: folded({ has_children: false }) }, 'topic'],
  ['a chat that says its first word', { chat: { id: 'chat-topic', seq: 4 } }, 'topic'],
])('%s replaces the structure', (_name, change, which) => {
  write();
  const before = held().shape;
  const rows = { project: project(), topic: topic(), leaf: leaf() };
  rows[which] = { ...rows[which], ...change, tree_seq: 3 };
  write(rows, 3);
  expect(held().shape).not.toBe(before);
});

it('a place that moves replaces the structure, and a chat that goes on talking does too, since its row is laid out by what it has said', () => {
  write({ topic: topic({ chat: { id: 'chat-topic', seq: 4 } }) });
  const before = held().shape;
  write({ topic: topic({ chat: { id: 'chat-topic', seq: 9 }, tree_seq: 2 }) }, 2);
  expect(held().shape).not.toBe(before);
  const afterChat = held().shape;
  write({ topic: topic({ chat: { id: 'chat-topic', seq: 9 }, parent_id: 'org', tree_seq: 3 }) }, 3);
  expect(held().shape).not.toBe(afterChat);
});

it('a row added or released replaces the structure', () => {
  write();
  const before = held().shape;
  treeWriter.branch('org', 'topic', [leaf(), treeNode({ id: 'second', kind: 'thread', parent_id: 'topic', thread: thread('idle', 1) })], 2);
  const added = held().shape;
  expect(added).not.toBe(before);
  treeWriter.releaseBranch('org', 'project');
  expect(held().shape).not.toBe(added);
});

it('a level that is read, or fails to be, replaces the structure', () => {
  write();
  const before = held().shape;
  treeWriter.branchState('org', 'topic', true, null);
  expect(held().shape).not.toBe(before);
});

it('a thread that changes its state under a place that carries no facts of the work below it replaces the structure', () => {
  write({ topic: { ...topic(), folded: null } });
  const before = held().shape;
  write({ topic: { ...topic(), folded: null, tree_seq: 2 }, leaf: leaf({ tree_seq: 2, thread: thread('running', 2) }) }, 2);
  expect(held().shape).not.toBe(before);
});

it('a place that carries no facts of the work below it is laid out by its own activity, which is then its structure', () => {
  write({ topic: { ...topic(), folded: null, activity_at: '2026-10-11T11:00:00.000Z' } });
  const before = held().shape;
  write({ topic: { ...topic(), folded: null, activity_at: '2026-10-11T12:00:00.000Z', tree_seq: 2 } }, 2);
  expect(held().shape).not.toBe(before);
});
