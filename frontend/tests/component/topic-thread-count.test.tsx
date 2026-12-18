/** How many threads a topic holds comes from the topic's own read; a thread that came, moved here or away, or was deleted
 * is the cue to read the topic again, and a change of name or of archiving is not. */
import { QueryClient, useQuery } from '@tanstack/react-query';
import { cleanup, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { client } from '@/api/client';
import type { EverythingFilter } from '@/api/everything';
import { nodeKey } from '@/api/nodes';
import { placeOfNode } from '@/features/navigation/places';
import { TopicThreads } from '@/features/topic/Threads';
import type { Topic, TreeNode } from '@/generated/api-types';
import { inventoryRow } from '../doubles/everything-row';
import { me, org } from '../doubles/fixtures';
import { treeNode } from '../doubles/tree-node';
import { show } from './support';

const owner = me(1, 'ada', 'Ada');
const root = org('team', 'acme', 'Acme', owner);
const topic: Topic = { ...root, kind: 'topic', id: 'topic', name: 'Release topic', parent_id: root.id, status: 'open', done_at: null, thread_display_state: null,
  path: [...root.path, { id: 'topic', kind: 'topic', name: 'Release topic', redacted: false }],
  thread_count: 0, attention: { blocked: 0, running: 0, waiting_approval: 0 }, work_attention: { uncommitted: 0, unpushed: 0, failed: 0 },
  default_environment_id: null, environments: [], last_activity_at: null, seq: 0,
  access: { ...root.access, permissions: ['topic.view', 'topic.interact', 'topic.start_threads', 'topic.manage'] } };

const held = vi.hoisted(() => ({ nodes: new Map<string, unknown>(), below: false, topicReads: 0 }));
vi.mock('@/realtime/stores/tree', async (original) => ({ ...await original<object>(), useOrgTree: () => ({ nodes: held.nodes as Map<string, TreeNode>, loaded: true, error: null }) }));
vi.mock('@/realtime/live', async (original) => ({ ...await original<object>(), useTreeChildren: () => ({ loaded: held.below, complete: held.below, error: null }) }));
vi.mock('@/api/everything', () => ({ everythingQuery: (reader: string, parent: string | null, filter: EverythingFilter) => ({
  queryKey: ['topic-thread-count', reader, parent, filter], initialPageParam: null,
  queryFn: () => Promise.resolve({ items: ['Alpha', 'Beta'].map((name) => inventoryRow({ id: name, kind: 'thread', parent_id: parent, name })), next_cursor: null }),
  getNextPageParam: () => null,
}) }));

const rows = (...names: string[]) => new Map(names.map((name, index) => [name, treeNode({ id: name, kind: 'thread', parent_id: topic.id, name, tree_seq: index })]));
/** The topic's own read, observed beside its list as the topic page does, and counted. */
function Page() {
  useQuery({ queryKey: nodeKey(topic.id), queryFn: () => { held.topicReads += 1; return Promise.resolve(topic); }, staleTime: Infinity });
  return <TopicThreads orgId={topic.org_id} topicId={topic.id} topic={placeOfNode(topic)} allowed owner={topic.owner} />;
}
const before = client.session.getState();
let cache: QueryClient;
beforeEach(() => {
  held.nodes = rows('Alpha', 'Beta'); held.below = true; held.topicReads = 0;
  cache = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.session.setState({ ...before, userId: owner.id, readerVersion: 1, status: 'signed_in' });
});
afterEach(() => { cleanup(); client.session.setState(before); });

async function opened() {
  const view = show(<Page />, cache);
  expect(await screen.findByRole('link', { name: 'Alpha' })).toBeVisible();
  await waitFor(() => expect(held.topicReads).toBe(1));
  return view;
}
const settle = () => new Promise((done) => setTimeout(done, 40));

it('reads the topic again when a thread has come', async () => {
  const view = await opened();
  held.nodes = rows('Alpha', 'Beta', 'Gamma');
  view.rerender(<Page />);
  await waitFor(() => expect(held.topicReads).toBe(2));
});

it('reads the topic again when a thread has gone elsewhere (moved out of it)', async () => {
  const view = await opened();
  held.nodes = new Map([...rows('Alpha', 'Beta')].map(([id, row]) => [id, id === 'Beta' ? { ...row, parent_id: 'another-topic' } : row]));
  view.rerender(<Page />);
  await waitFor(() => expect(held.topicReads).toBe(2));
});

it('reads the topic again when a thread has been deleted', async () => {
  const view = await opened();
  held.nodes = new Map([...rows('Alpha', 'Beta')].map(([id, row]) => [id, id === 'Beta' ? { ...row, deleted: true } : row]));
  view.rerender(<Page />);
  await waitFor(() => expect(held.topicReads).toBe(2));
});

it('does not read the topic again for a thread that was archived or renamed: they are still its threads', async () => {
  const view = await opened();
  held.nodes = new Map([...rows('Alpha', 'Beta')].map(([id, row]) => [id, id === 'Beta' ? { ...row, archived: true, name: 'Beta, archived' } : row]));
  view.rerender(<Page />);
  await settle();
  expect(held.topicReads).toBe(1);
});

it('does not read the topic again when the topic\'s rows first arrive', async () => {
  held.nodes = new Map(); held.below = false;
  const view = show(<Page />, cache);
  expect(await screen.findByRole('link', { name: 'Alpha' })).toBeVisible();
  await waitFor(() => expect(held.topicReads).toBe(1));
  held.nodes = rows('Alpha', 'Beta'); held.below = true;
  view.rerender(<Page />);
  await settle();
  expect(held.topicReads).toBe(1);
});
