/** A thread far from view changing its state is said by its own row and the places above it, and the tree is not laid out again. */
import type * as RouterModule from '@tanstack/react-router';
import { act, cleanup, screen, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, expect, it, vi } from 'vitest';
import { NodeTree } from '@/features/navigation/NodeTree';
import type { TreeView } from '@/features/navigation/treeRows';
import type { TreeNode } from '@/generated/api-types';
import { i18n } from '@/i18n';
import { treeWriter, useOrgStructure } from '@/realtime/stores/tree';
import { display } from '../doubles/thread-display';
import { treeNode } from '../doubles/tree-node';
import { show } from './support';

vi.mock('@tanstack/react-router', async (loadRouter) => ({ ...await loadRouter<typeof RouterModule>(), Link: ({ children }: { children: ReactNode }) => <a href="#thread">{children}</a>, useRouter: () => ({ invalidate: vi.fn() }), useNavigate: () => vi.fn() }));
vi.mock('@/features/navigation/NodeMenu', async (loadOriginal) => ({ ...await loadOriginal<object>(), NodeContextMenu: ({ children }: { children: ReactNode }) => children, NodeMakeButton: () => null, NodeMenuButton: () => null, useIsPending: () => false }));
vi.mock('@/features/navigation/NodeDialogs', async (loadOriginal) => ({ ...await loadOriginal<object>(), openNodeDialog: vi.fn() }));
vi.mock('@/features/chat/open', async (loadOriginal) => ({ ...await loadOriginal<object>(), isPlainClick: () => true, useOpenPath: () => vi.fn() }));
vi.mock('@/features/navigation/places', async (original) => ({ ...await original<object>(), PlaceLink: ({ place, children, ...props }: { place: { id: string }; children: ReactNode }) => <a href={`#${place.id}`} {...props}>{children}</a> }));

afterEach(() => { cleanup(); treeWriter.clear(); });

const folded = (urgency: 'running' | null, waiting = 0): NonNullable<TreeNode['folded']> => ({ has_children: true, waiting, unread: false, mentions: 0, urgency });
const thread = (state: 'idle' | 'running', seq: number, waiting = 0): NonNullable<TreeNode['thread']> => ({
  state, blocked_reason: null, pending_approvals: waiting, activity_seq: seq, last_activity_at: '2026-10-11T11:00:00.000Z', display: display(state, { seq }),
  attention: { uncommitted: null, unpushed: null, failed: false, as_of: null, stale: false, reason: null },
});
/** The tree as the feed writes it when the thread `near` or `far` is in the state, with what the places above it carry. */
function write(running: string | null, seq: number): void {
  const carried = (id: string) => (running === id ? folded('running') : folded(null));
  const rows = [
    treeNode({ id: 'org', kind: 'org', parent_id: null, folded: folded(running === null ? null : 'running'), tree_seq: seq }),
    treeNode({ id: 'project', kind: 'project', parent_id: 'org', name: 'Project', folded: folded(running === null ? null : 'running'), tree_seq: seq }),
    ...['one', 'two'].flatMap((key) => [
      treeNode({ id: `topic-${key}`, kind: 'topic', parent_id: 'project', name: `Topic ${key}`, folded: carried(`thread-${key}`), topic: { status: 'open', tag_ids: [] }, tree_seq: running === `thread-${key}` ? seq : 1 }),
      treeNode({ id: `thread-${key}`, kind: 'thread', parent_id: `topic-${key}`, name: `Thread ${key}`, thread: thread(running === `thread-${key}` ? 'running' : 'idle', running === `thread-${key}` ? seq : 1), tree_seq: running === `thread-${key}` ? seq : 1 }),
    ]),
  ];
  const [org, project, ...rest] = rows;
  treeWriter.branches('org', [
    { parent: 'org', rows: [project!], seq, ancestors: [org!] },
    { parent: 'project', rows: rest.filter((row) => row.kind === 'topic'), seq },
    ...['one', 'two'].map((key) => ({ parent: `topic-${key}`, rows: rest.filter((row) => row.id === `thread-${key}`), seq })),
  ]);
}

const VIEW: TreeView = {};
const OPEN = new Set(['org', 'project', 'topic-one', 'topic-two']);
const drawn = { host: 0 };

function Host() {
  const tree = useOrgStructure('org');
  drawn.host += 1;
  return <NodeTree orgId="org" tree={tree} rootId="org" view={VIEW} expanded={OPEN} onExpandedChange={vi.fn()} currentId={null} locale="en" me="reader" />;
}

const row = (id: string) => document.querySelector<HTMLElement>(`[data-tree-row="${id}"]`)!;

it('says a far thread\'s new state in its own row and in the places above it, and does not draw the tree again', () => {
  write(null, 1);
  drawn.host = 0;
  show(<Host />);
  expect(within(row('thread-two')).getByRole('img', { name: i18n.t('state.idle') })).toBeVisible();
  const draws = drawn.host;
  const rowTwo = row('thread-two');

  act(() => write('thread-two', 2));

  expect(within(row('thread-two')).getByRole('img', { name: i18n.t('state.running') })).toBeVisible();
  expect(within(row('topic-two')).getByRole('img', { name: i18n.t('navigation.holds.running') })).toBeVisible();
  expect(within(row('project')).getByRole('img', { name: i18n.t('navigation.holds.running') })).toBeVisible();
  // The other topic's row says nothing of it, and the rows stand where they stood: the same elements, the same tree.
  expect(within(row('topic-one')).queryByRole('img', { name: i18n.t('navigation.holds.running') })).toBeNull();
  expect(row('thread-two')).toBe(rowTwo);
  expect(drawn.host).toBe(draws);
});

it('says the decisions that wait in a far thread in its row and in the places above it', () => {
  write(null, 1);
  show(<Host />);
  const topic = treeNode({ id: 'topic-two', kind: 'topic', parent_id: 'project', name: 'Topic two', topic: { status: 'open', tag_ids: [] }, tree_seq: 3, folded: { has_children: true, waiting: 2, unread: false, mentions: 0, urgency: null } });
  const leaf = treeNode({ id: 'thread-two', kind: 'thread', parent_id: 'topic-two', name: 'Thread two', thread: thread('idle', 3, 2), tree_seq: 3 });
  act(() => treeWriter.branches('org', [{ parent: 'topic-two', rows: [leaf], seq: 3, ancestors: [topic] }]));
  expect(within(row('thread-two')).getByText(i18n.t('navigation.approvalsWaiting', { count: 2 }))).toBeInTheDocument();
  // An open place says what waits in it only when it is closed: the topic, open, does not say it twice.
  expect(within(row('topic-two')).queryByText(i18n.t('places.tree.approvalsInside', { count: 2 }))).toBeNull();
});

it('a rename is laid out again, from the rows as they stand', () => {
  write('thread-one', 2);
  drawn.host = 0;
  show(<Host />);
  const draws = drawn.host;
  const topic = treeNode({ id: 'topic-one', kind: 'topic', parent_id: 'project', name: 'Renamed topic', topic: { status: 'open', tag_ids: [] }, tree_seq: 5, folded: folded('running') });
  act(() => treeWriter.branches('org', [{ parent: 'project', rows: [topic, treeNode({ id: 'topic-two', kind: 'topic', parent_id: 'project', name: 'Topic two', topic: { status: 'open', tag_ids: [] }, folded: folded(null) })], seq: 5 }]));
  expect(drawn.host).toBeGreaterThan(draws);
  expect(row('topic-one').textContent).toContain('Renamed topic');
  // The thread under it still says what it was doing when the tree was laid out again.
  expect(within(row('thread-one')).getByRole('img', { name: i18n.t('state.running') })).toBeVisible();
});
