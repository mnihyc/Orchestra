/** What a change far away asks of the tree's writer: hundreds of windows that hold what they held write nothing. */
import { afterEach, expect, it } from 'vitest';
import type { TreeNode } from '@/generated/api-types';
import { treeWriter, useTreeStore } from '@/realtime/stores/tree';
import { changedRows, RowTable } from '@/realtime/stores/treeTable';
import { display } from '../doubles/thread-display';
import { treeNode } from '../doubles/tree-node';

const folded = (urgency: 'running' | null): NonNullable<TreeNode['folded']> => ({ has_children: true, waiting: 0, unread: false, mentions: 0, urgency });
const thread = (state: 'idle' | 'running', seq: number): NonNullable<TreeNode['thread']> => ({
  state, blocked_reason: null, pending_approvals: 0, activity_seq: seq, last_activity_at: '2026-10-11T11:00:00.000Z', display: display(state, { seq }),
  attention: { uncommitted: null, unpushed: null, failed: false, as_of: null, stale: false, reason: null },
});
const TOPICS = Array.from({ length: 30 }, (_, at) => at);
/** The rows as one frame of the line brings them: every window is parsed anew, so no row is the object it was. */
function frame(running: number | null, seq: number, topics = TOPICS): { parent: string; rows: TreeNode[]; ancestors: TreeNode[]; seq: number }[] {
  const org = treeNode({ id: 'org', kind: 'org', parent_id: null, tree_seq: seq, folded: folded(running === null ? null : 'running') });
  const project = treeNode({ id: 'project', kind: 'project', parent_id: 'org', tree_seq: seq, folded: folded(running === null ? null : 'running') });
  const places = topics.map((at) => treeNode({ id: `topic-${at}`, kind: 'topic', parent_id: 'project', tree_seq: running === at ? seq : 1, folded: folded(running === at ? 'running' : null), topic: { status: 'open', tag_ids: [] } }));
  const threads = topics.map((at) => treeNode({ id: `thread-${at}`, kind: 'thread', parent_id: `topic-${at}`, tree_seq: running === at ? seq : 1, thread: thread(running === at ? 'running' : 'idle', running === at ? seq : 1) }));
  return structuredClone([
    { parent: 'org', rows: [project], ancestors: [org], seq },
    { parent: 'project', rows: places, ancestors: [org, project], seq },
    ...topics.map((at) => ({ parent: `topic-${at}`, rows: [threads[at]!], ancestors: [org, project, places[at]!], seq })),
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

it('the rows a page read in a place the tree shows stay when the page leaves, folded or open; a search leaves none behind', () => {
  const org = treeNode({ id: 'org', kind: 'org', parent_id: null, folded: folded(null) });
  const project = treeNode({ id: 'project', kind: 'project', parent_id: 'org', folded: folded(null) });
  const topic = treeNode({ id: 'topic', kind: 'topic', parent_id: 'project', folded: folded(null), topic: { status: 'open', tag_ids: [] } });
  const one = treeNode({ id: 'thread', kind: 'thread', parent_id: 'topic', thread: thread('idle', 1) });
  // The tree holds the org's level (the project is shown, folded); a home screen read everything below the org.
  treeWriter.branch('org', 'org', [project], 1, [], [org]);
  treeWriter.branch('org', 'below:org', [project, topic, one], 1, [], [org]);
  treeWriter.branch('org', 'search:thread', [one], 1, [], [org, project, topic]);
  treeWriter.forgetBranch('org', 'search:thread');
  expect(held().nodes.has('thread')).toBe(true);
  treeWriter.forgetBranch('org', 'below:org');
  expect([...held().nodes.keys()].sort()).toEqual(['org', 'project', 'thread', 'topic']);
  // A write that follows does not take them out.
  treeWriter.branch('org', 'org', [project], 2, [], [org]);
  expect(held().nodes.has('thread')).toBe(true);
});

it('a page that leaves takes the rows of a place the tree does not show', () => {
  const org = treeNode({ id: 'org', kind: 'org', parent_id: null, folded: folded(null) });
  const project = treeNode({ id: 'project', kind: 'project', parent_id: 'org', folded: folded(null) });
  const one = treeNode({ id: 'thread', kind: 'thread', parent_id: 'project', thread: thread('idle', 1) });
  treeWriter.branch('org', 'below:project', [one], 1, [], [org, project]);
  treeWriter.forgetBranch('org', 'below:project');
  expect(held().nodes.has('thread')).toBe(false);
});

const MANY = Array.from({ length: 400 }, (_, at) => at);

it('a change far below puts its rows beside the rows the tree holds, and copies none of them', () => {
  treeWriter.branches('org', frame(null, 1, MANY));
  const first = held();
  expect(first.nodes.size).toBe(802);
  treeWriter.branches('org', frame(7, 2, MANY));
  const second = held();
  // The rows it held are the base of the rows it holds now; the thread and the places above it, six of the rows, lie beside it.
  expect(second.nodes).toBeInstanceOf(RowTable);
  expect((second.nodes as RowTable).base).toBe(first.nodes instanceof RowTable ? first.nodes.base : first.nodes);
  expect((second.nodes as RowTable).beside.size).toBe(changedRows(first.nodes, second.nodes).length);
  expect(changedRows(first.nodes, second.nodes).sort()).toEqual(['org', 'project', 'thread-7', 'topic-7']);
  treeWriter.branches('org', frame(9, 3, MANY));
  const third = held();
  expect((third.nodes as RowTable).base).toBe((second.nodes as RowTable).base);
  expect(changedRows(second.nodes, third.nodes).sort()).toEqual(['org', 'project', 'thread-9', 'topic-9']);
  // Every row reads as it did, and the tree is as long as it was.
  expect(third.nodes.size).toBe(802);
  expect(third.nodes.get('thread-9')?.thread?.state).toBe('running');
  expect(third.nodes.get('thread-7')?.thread?.state).toBe('running');
  expect(third.nodes.get('thread-8')).toBe(first.nodes.get('thread-8'));
  expect(third.shape).toBe(first.shape);
});

it('the personal icon of a thread is one row beside the rows the tree holds', () => {
  treeWriter.branches('org', frame(null, 1, MANY));
  const before = held();
  treeWriter.display('thread-3', display('blocked', { seq: 9 }));
  expect(held().nodes.get('thread-3')?.thread?.display.state).toBe('blocked');
  expect(changedRows(before.nodes, held().nodes)).toEqual(['thread-3']);
  expect(held().nodes.get('thread-4')).toBe(before.nodes.get('thread-4'));
});

it('a row that leaves takes the rows it held with it, those written beside them among the rows that stay', () => {
  treeWriter.branches('org', frame(null, 1, MANY));
  treeWriter.branches('org', frame(5, 2, MANY));
  expect(held().nodes).toBeInstanceOf(RowTable);
  // A place of the project is gone from its level: it and what lay under it go, and the rows written beside the base remain as they were.
  const windows = frame(5, 3, MANY).filter((write) => write.parent !== 'org')
    .map((write) => write.parent === 'project' ? { ...write, rows: write.rows.filter((row) => row.id !== 'topic-11') }
      : write.parent === 'topic-11' ? { parent: 'topic-11', rows: [], ancestors: [], seq: 3 } : write);
  treeWriter.branches('org', windows);
  expect(held().nodes.has('topic-11')).toBe(false);
  expect(held().nodes.has('thread-11')).toBe(false);
  expect(held().nodes.get('thread-5')?.thread?.state).toBe('running');
  expect(held().nodes.size).toBe(800);
});

it('a place that comes again without the facts of the work below it keeps the facts the tree held, and the structure with them', () => {
  treeWriter.branches('org', frame(7, 2));
  const before = held();
  expect(before.nodes.get('project')?.folded?.urgency).toBe('running');
  const bare = treeNode({ id: 'project', kind: 'project', parent_id: 'org', tree_seq: 3, folded: null });
  const org = treeNode({ id: 'org', kind: 'org', parent_id: null, tree_seq: 3, folded: null });
  treeWriter.branches('org', [{ parent: 'org', rows: [bare], ancestors: [org], seq: 3 }]);
  expect(held().nodes.get('project')?.folded?.urgency).toBe('running');
  expect(held().nodes.get('org')?.folded?.urgency).toBe('running');
  expect(held().shape).toBe(before.shape);
});
