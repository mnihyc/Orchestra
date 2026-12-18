/** A topic's list of threads is read beside the topic; the topic's own rows come later and tell it when a thread came, went or changed. */
import { cleanup, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { client } from '@/api/client';
import type { EverythingFilter } from '@/api/everything';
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

/** What the tree holds, whether the topic's own rows have come, what the server lists, and the searches it was read with. */
const held = vi.hoisted(() => ({ nodes: new Map<string, unknown>(), below: false, served: [] as string[], pageOf: 50, reads: [] as string[] }));
vi.mock('@/realtime/stores/tree', async (original) => ({ ...await original<object>(), useOrgTree: () => ({ nodes: held.nodes as Map<string, TreeNode>, loaded: true, error: null }) }));
vi.mock('@/realtime/live', async (original) => ({ ...await original<object>(), useTreeChildren: () => ({ loaded: held.below, complete: held.below, error: null }) }));
vi.mock('@/api/everything', () => ({ everythingQuery: (reader: string, parent: string | null, filter: EverythingFilter) => ({
  queryKey: ['topic-threads-reread', reader, parent, filter], initialPageParam: null,
  queryFn: () => {
    held.reads.push(filter.q);
    const items = held.served.filter((name) => name.includes(filter.q)).map((name) => inventoryRow({ id: name, kind: 'thread', parent_id: parent, name }));
    return Promise.resolve({ items: items.slice(0, held.pageOf), next_cursor: items.length > held.pageOf ? 'later' : null });
  },
  getNextPageParam: (last: { next_cursor: string | null }) => last.next_cursor,
}) }));

const rows = (...names: string[]) => new Map(names.map((name, index) => [name, treeNode({ id: name, kind: 'thread', parent_id: topic.id, name, tree_seq: index })]));
const list = () => <TopicThreads orgId={topic.org_id} topicId={topic.id} topic={placeOfNode(topic)} allowed owner={topic.owner} />;
const before = client.session.getState();
beforeEach(() => {
  held.nodes = new Map(); held.below = false; held.served = ['Alpha', 'Beta']; held.pageOf = 50; held.reads.length = 0;
  client.session.setState({ ...before, userId: owner.id, readerVersion: 1, status: 'signed_in' });
});
afterEach(() => { cleanup(); client.session.setState(before); });

it('is not read again when the topic\'s own rows arrive and name only threads it already lists', async () => {
  const view = show(list());
  expect(await screen.findByRole('link', { name: 'Alpha' })).toBeVisible();
  expect(held.reads).toEqual(['']);
  held.nodes = rows('Alpha', 'Beta'); held.below = true;
  view.rerender(list());
  await new Promise((settle) => setTimeout(settle, 30));
  expect(held.reads).toEqual(['']);
  // From then on a thread that comes is a change, and the list is read again for it.
  held.served = ['Alpha', 'Beta', 'Gamma']; held.nodes = rows('Alpha', 'Beta', 'Gamma');
  view.rerender(list());
  await waitFor(() => expect(held.reads).toEqual(['', '']));
  expect(await screen.findByRole('link', { name: 'Gamma' })).toBeVisible();
});

it('is read again when the rows that arrive name a thread it lacks', async () => {
  const view = show(list());
  expect(await screen.findByRole('link', { name: 'Alpha' })).toBeVisible();
  // A thread made between the list's read and the rows' read: the rows name it, the list does not hold it.
  held.served = ['Alpha', 'Beta', 'Gamma']; held.nodes = rows('Alpha', 'Beta', 'Gamma'); held.below = true;
  view.rerender(list());
  await waitFor(() => expect(held.reads).toEqual(['', '']));
  expect(await screen.findByRole('link', { name: 'Gamma' })).toBeVisible();
});

it('is read again at the rows\' arrival where it cannot be seen to hold them all: a list with further pages', async () => {
  held.served = ['Alpha', 'Beta', 'Gamma']; held.pageOf = 2;
  const view = show(list());
  expect(await screen.findByRole('link', { name: 'Alpha' })).toBeVisible();
  held.nodes = rows('Alpha', 'Beta'); held.below = true;
  view.rerender(list());
  await waitFor(() => expect(held.reads).toEqual(['', '']));
});
