/** What a change of a few rows tells: the readers of those rows, the readers of names only where the structure changed, the rows below a place by structure. */
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';
import type { TreeNode } from '@/generated/api-types';
import { sameNameTrees, treeWriter, useOrgStructure, useRowsBelow, useTreeNode, useTreeStore } from '@/realtime/stores/tree';
import { display } from '../doubles/thread-display';
import { treeNode } from '../doubles/tree-node';

const folded = (urgency: 'running' | null): NonNullable<TreeNode['folded']> => ({ has_children: true, waiting: 0, unread: false, mentions: 0, urgency });
const thread = (state: 'idle' | 'running', seq: number): NonNullable<TreeNode['thread']> => ({
  state, blocked_reason: null, pending_approvals: 0, activity_seq: seq, last_activity_at: '2026-10-11T11:00:00.000Z', display: display(state, { seq }),
  attention: { uncommitted: null, unpushed: null, failed: false, as_of: null, stale: false, reason: null },
});
const TOPICS = Array.from({ length: 300 }, (_, at) => at);
/** The tree as the feed writes it, the thread `running` running and the places above it saying so. */
function write(running: number | null, seq: number, name = 'Project'): void {
  const some = (id: number | null) => (running === id ? 'running' as const : null);
  const org = treeNode({ id: 'org', kind: 'org', parent_id: null, tree_seq: seq, folded: folded(running === null ? null : 'running') });
  const project = treeNode({ id: 'project', kind: 'project', parent_id: 'org', name, tree_seq: seq, folded: folded(running === null ? null : 'running') });
  const topics = TOPICS.map((at) => treeNode({ id: `topic-${at}`, kind: 'topic', parent_id: 'project', tree_seq: running === at ? seq : 1, folded: folded(some(at)), topic: { status: 'open', tag_ids: [] } }));
  const threads = TOPICS.map((at) => treeNode({ id: `thread-${at}`, kind: 'thread', parent_id: `topic-${at}`, tree_seq: running === at ? seq : 1, thread: thread(running === at ? 'running' : 'idle', running === at ? seq : 1) }));
  treeWriter.branches('org', structuredClone([
    { parent: 'org', rows: [project], ancestors: [org], seq },
    { parent: 'project', rows: topics, ancestors: [org, project], seq },
    ...TOPICS.map((at) => ({ parent: `topic-${at}`, rows: [threads[at]!], ancestors: [org, project, topics[at]!], seq })),
  ]));
}
const held = () => useTreeStore.getState().byOrg.get('org')!;
afterEach(() => { cleanup(); treeWriter.clear(); });

it('tells the readers of the rows that changed, and none of the others', () => {
  write(null, 1);
  write(null, 1);
  const reads: Record<string, number> = { 'thread-3': 0, 'thread-4': 0, 'topic-3': 0, topic: 0, project: 0, org: 0 };
  const watch = (id: string, key = id) => renderHook(() => { reads[key] = (reads[key] ?? 0) + 1; return useTreeNode(id); });
  const views = [watch('thread-3'), watch('thread-4'), watch('topic-3'), watch('project'), watch('org')];
  const before = { ...reads };
  act(() => write(3, 2));
  expect(views[0]?.result.current?.thread?.state).toBe('running');
  expect(views[2]?.result.current?.folded?.urgency).toBe('running');
  expect(views[3]?.result.current?.folded?.urgency).toBe('running');
  expect(views[4]?.result.current?.folded?.urgency).toBe('running');
  // The reader of a row that did not change was not drawn again.
  expect(reads['thread-4']).toBe(before['thread-4']);
  for (const id of ['thread-3', 'topic-3', 'project', 'org']) expect(reads[id], id).toBeGreaterThan(before[id] ?? 0);
});

it('tells the readers of a personal icon of the one thread', () => {
  write(null, 1);
  const reads = { three: 0, four: 0 };
  const three = renderHook(() => { reads.three += 1; return useTreeNode('thread-3'); });
  renderHook(() => { reads.four += 1; return useTreeNode('thread-4'); });
  const before = { ...reads };
  act(() => treeWriter.display('thread-3', display('blocked', { seq: 8 })));
  expect(three.result.current?.thread?.display.state).toBe('blocked');
  expect(reads.three).toBeGreaterThan(before.three);
  expect(reads.four).toBe(before.four);
});

it('tells the readers of a row that left, and of every row of a tree that did', () => {
  write(null, 1);
  const gone = renderHook(() => useTreeNode('thread-9'));
  expect(gone.result.current).not.toBeNull();
  act(() => { treeWriter.drop('topic-9'); });
  expect(gone.result.current).toBeNull();
  const all = renderHook(() => useTreeNode('thread-5'));
  expect(all.result.current).not.toBeNull();
  act(() => treeWriter.evict('org'));
  expect(all.result.current).toBeNull();
});

it('says names are the names they were where the structure is the one it was, without looking at the rows', () => {
  write(null, 1);
  write(null, 1);
  const before = useTreeStore.getState().byOrg;
  act(() => write(7, 2));
  const after = useTreeStore.getState().byOrg;
  expect(after).not.toBe(before);
  const looked = { rows: 0 };
  // The rows of the later tree are looked at through this, which counts: a tree of the same structure is asked nothing.
  const watched = new Map([...after].map(([id, tree]) => [id, { ...tree, nodes: new Proxy(tree.nodes, { get(target, key) { if (key === 'values') looked.rows += 1; const value = Reflect.get(target, key, target) as unknown; return typeof value === 'function' ? (value as (...more: unknown[]) => unknown).bind(target) : value; } }) }]));
  expect(sameNameTrees(before, watched)).toBe(true);
  expect(looked.rows).toBe(0);
  // A rename is a change of structure, and is found.
  act(() => write(7, 3, 'Renamed'));
  expect(sameNameTrees(after, useTreeStore.getState().byOrg)).toBe(false);
});

it('keeps the identity of the names while a change of structure leaves them, and replaces it for a rename, a move, a deletion and a row that comes', () => {
  write(null, 1);
  const names = () => held().names;
  const first = names();
  expect(first).toBeDefined();
  // A document counted under a place is a change of structure that no label reads.
  const topic = treeNode({ id: 'topic-3', kind: 'topic', parent_id: 'project', tree_seq: 5, docs: 2, docs_seq: 4, folded: folded(null), topic: { status: 'open', tag_ids: [] } });
  treeWriter.branches('org', [{ parent: 'project', rows: [topic, ...TOPICS.filter((at) => at !== 3).map((at) => held().nodes.get(`topic-${at}`)!)], seq: 5, ancestors: [] }]);
  expect(held().nodes.get('topic-3')?.docs).toBe(2);
  expect(names()).toBe(first);
  const renamed = { ...held().nodes.get('topic-4')!, name: 'Renamed', tree_seq: 6 };
  treeWriter.branches('org', [{ parent: 'project', rows: [renamed, ...TOPICS.filter((at) => at !== 4).map((at) => held().nodes.get(`topic-${at}`)!)], seq: 6, ancestors: [] }]);
  expect(names()).not.toBe(first);
  const second = names();
  treeWriter.branches('org', [{ parent: 'project', rows: [{ ...held().nodes.get('topic-5')!, archived: true, tree_seq: 7 }, ...TOPICS.filter((at) => at !== 5).map((at) => held().nodes.get(`topic-${at}`)!)], seq: 7, ancestors: [] }]);
  expect(names()).not.toBe(second);
  const third = names();
  treeWriter.branches('org', [{ parent: 'project', rows: [...TOPICS.map((at) => held().nodes.get(`topic-${at}`)!), treeNode({ id: 'topic-new', kind: 'topic', parent_id: 'project', tree_seq: 8, topic: { status: 'open', tag_ids: [] } })], seq: 8, ancestors: [] }]);
  expect(names()).not.toBe(third);
});

it('reads the rows below a place by the structure of the tree, and again where a row moves in', () => {
  write(null, 1);
  const below = renderHook(() => useRowsBelow('org', 'topic-3'));
  expect([...below.result.current.keys()]).toEqual(['thread-3']);
  const first = below.result.current;
  // A change of a thread under the place gives the new row; a change elsewhere leaves the rows as they were.
  act(() => write(8, 2));
  expect(below.result.current).toBe(first);
  act(() => write(3, 3));
  expect(below.result.current).not.toBe(first);
  expect(below.result.current.get('thread-3')?.thread?.state).toBe('running');
  // A row that moves under the place is below it.
  const moved = treeNode({ id: 'thread-8', kind: 'thread', parent_id: 'topic-3', tree_seq: 9, thread: thread('idle', 1) });
  act(() => treeWriter.branches('org', [{ parent: 'topic-3', rows: [held().nodes.get('thread-3')!, moved], seq: 9, ancestors: [] }]));
  expect([...below.result.current.keys()].sort()).toEqual(['thread-3', 'thread-8']);
});

it('keeps the structure of a tree the one it was while threads change their state, for the readers of it', () => {
  write(null, 1);
  const seen: object[] = [];
  renderHook(() => { const tree = useOrgStructure('org'); seen.push(tree); return tree; });
  const before = held().shape;
  act(() => write(5, 2));
  act(() => write(6, 3));
  expect(held().shape).toBe(before);
  expect(seen).toHaveLength(1);
});
