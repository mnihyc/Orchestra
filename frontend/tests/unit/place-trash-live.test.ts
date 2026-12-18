/** A place moved to the trash leaves the left bar at once and comes back with Undo; the thread views its deletion closed are
 * read again when it is brought back; the conversation says the place went to the Trash; the Trash's own words are true. */
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { actSucceeded, findAct, followWith, treeChanges } from '@/api/acts';
import { client } from '@/api/client';
import { hierarchyFeed } from '@/api/hierarchyFeed';
import { queryClient } from '@/api/query';
import { sayDeleted } from '@/api/shortcuts';
import { markerSentence } from '@/features/timeline/items/Marker';
import type { MarkerPayload, OrgTreeGetReply, Shortcut, Thread } from '@/generated/api-types';
import { i18n, setLocale } from '@/i18n';
import type { FeedListener, RealtimeSocket } from '@/realtime/socket';
import { tellThreadsReturned, threadsClosedIn, threadWriter } from '@/realtime/stores/thread';
import { treeWriter, useTreeStore } from '@/realtime/stores/tree';
import { createHierarchyFeeds } from '@/realtime/treeFeed';
import { makeGroup, makeTab } from '@/features/workbench/layout';
import { nameFromTree, useWorkbench } from '@/features/workbench/store';
import { ACME } from '../doubles/fixtures';
import { listedTreeNode, treeNode } from '../doubles/tree-node';
import { World } from '../doubles/world';
import { ADA } from './general-access-fixtures';

interface Reply { data?: OrgTreeGetReply; error?: unknown; response: Response }
const calls = vi.hoisted(() => ({ get: vi.fn<() => Promise<Reply>>() }));
vi.mock('@/api/client', async (load) => ({ ...await load<object>(), api: { GET: calls.get } }));

const initial = client.session.getState();
const org = treeNode({ id: 'org', kind: 'org', parent_id: null, tree_seq: 1 });
const project = treeNode({ id: 'project', kind: 'project', parent_id: 'org', tree_seq: 2 });
const topic = treeNode({ id: 'topic', kind: 'topic', parent_id: 'project', tree_seq: 3 });
const thread = treeNode({ id: 'thread', kind: 'thread', parent_id: 'topic', tree_seq: 4 });
const other = treeNode({ id: 'other', kind: 'topic', parent_id: 'project', tree_seq: 5 });
const row = (id: string) => useTreeStore.getState().byOrg.get('org')?.nodes.get(id);
const followed: string[] = [];

beforeEach(() => {
  followed.length = 0;
  followWith({
    trees: () => followed.push('trees'), thread: () => undefined, document: () => undefined, counters: () => undefined,
    placeDeleted: (id) => { followed.push(`deleted:${id}`); treeWriter.drop(id); },
    placeRestored: (id) => followed.push(`restored:${id}`),
  });
  // A new reader first: the trees are those of the reader they are read for. The left bar holds the open branches' pages.
  client.session.setState({ status: 'signed_in', userId: 'reader', readerVersion: (client.session.getState().readerVersion ?? 0) + 1 });
  treeWriter.branch('org', 'org', [project], 5, [], [org]);
  treeWriter.branch('org', 'project', [topic, other], 5);
  treeWriter.branch('org', 'topic', [thread], 5);
});
afterEach(async () => {
  treeWriter.clear();
  queryClient.clear();
  threadWriter.clear();
  client.session.setState(initial);
  calls.get.mockReset();
  await setLocale('en');
});

it('drops a deleted place and what lies under it from the left bar at the answer, before any feed says so', async () => {
  await actSucceeded({ method: 'DELETE', path: '/nodes/topic', answer: { deletion_id: 'deletion' } });
  expect(followed).toContain('deleted:topic');
  expect(row('topic')?.deleted).toBe(true);
  expect(row('thread')?.deleted).toBe(true);
  expect(row('project')?.deleted).toBe(false);
  expect(row('other')?.deleted).toBe(false);
  // A page of the project read before the deletion does not bring it back; the restore's newer row does.
  treeWriter.branch('org', 'project', [topic, other], 5);
  expect(row('topic')?.deleted).toBe(true);
  treeWriter.apply('org', [{ ...topic, tree_seq: 9 }], 9);
  expect(row('topic')?.deleted).toBe(false);
});

it('asks for the thread views that the deletion closed to be read again when the place is brought back', async () => {
  await actSucceeded({ method: 'POST', path: '/nodes/topic/restore', answer: { ...topic, id: 'topic' } });
  expect(followed).toContain('restored:topic');
  const world = new World(), person = world.people.get('ada'), placed = world.places.rowOf(ACME.mainThread);
  if (person === undefined || placed === undefined) throw new Error('A native thread is required');
  const native = world.threads.thread(person, placed);
  const inTopic: Thread = { ...native, id: 'in-topic', path: [...native.path.slice(0, -1), { ...native.path.at(-1)!, id: 'topic' }] };
  const elsewhere: Thread = { ...native, id: 'elsewhere' };
  const revoked: Thread = { ...inTopic, id: 'revoked' };
  for (const one of [inTopic, elsewhere, revoked]) threadWriter.reset(one.id, { thread: one }, false);
  threadWriter.closed('in-topic', 'deleted');
  threadWriter.closed('elsewhere', 'deleted');
  threadWriter.closed('revoked', 'revoked');
  const ids = (place: string) => threadsClosedIn(place).map((target) => typeof target === 'string' ? target : target.threadId);
  expect(ids('topic')).toEqual(['in-topic']);
  expect(ids('in-topic')).toEqual(['in-topic']);
});

it('lets the tree name again a hidden tab whose thread came back, which its view had named "Thread unavailable"', () => {
  const hidden = makeTab('page', { href: '/thread/in-topic' }), other = makeTab('page', { href: '/thread/elsewhere' });
  useWorkbench.setState({ layout: { ...useWorkbench.getState().layout, main: makeGroup([hidden, other]) } });
  const unavailable = { title: 'Thread unavailable', source: 'view' as const };
  useWorkbench.getState().setNamed(hidden.id, unavailable);
  useWorkbench.getState().setNamed(other.id, unavailable);
  // The live connection tells it through the thread store, as Undo's answer does; it reaches no screen itself.
  tellThreadsReturned(new Set(['in-topic']));
  expect(useWorkbench.getState().named.get(hidden.id)?.source).toBe('cache');
  expect(useWorkbench.getState().named.get(other.id)?.source).toBe('view');
  nameFromTree(new Set(['elsewhere']));
  expect(useWorkbench.getState().named.get(other.id)?.source).toBe('cache');
});

it('takes a place out of the left bar when its contents are not found, rather than leaving Try again under it', async () => {
  const listed = (id: string, kind: 'org' | 'project' | 'topic', parent: string | null, seq: number) => listedTreeNode({ id, kind, parent_id: parent, tree_seq: seq });
  calls.get.mockImplementation(() => Promise.resolve({ data: { seq: 5, since: null, complete: true, feed: hierarchyFeed(), page_size: 50,
    ancestors: [listed('org', 'org', null, 1)], nodes: [listed('project', 'project', 'org', 2), listed('topic', 'topic', 'project', 3)] }, response: new Response(null, { status: 200 }) }));
  const listeners: FeedListener[] = [];
  const subscribe = vi.fn<RealtimeSocket['subscribe']>((_feed, listener) => { listeners.push(listener); return { unsubscribe: vi.fn() }; });
  const feeds = createHierarchyFeeds({ subscribe });
  feeds.watch('org', 'org');
  await vi.waitFor(() => expect(row('topic')?.deleted).toBe(false));
  calls.get.mockImplementation(() => Promise.resolve({ error: { type: 'orch:error:not_found', code: 'not_found', title: 'Not found', detail: '', status: 404, request_id: 'r' },
    response: new Response(null, { status: 404 }) }));
  feeds.watch('org', 'topic');
  await vi.waitFor(() => expect(row('topic')?.deleted).toBe(true));
  expect(row('project')?.deleted).toBe(false);
  feeds.dispose();
});

it('reads the lists of shortcuts shown again when what they point to goes to the trash or comes back, by the act or the live tree', () => {
  const shortcuts = { missing: [{ key: ['shortcuts'] }, { key: ['favorites'], exact: true }, { key: ['names'] }], allObserved: true, cancelPending: true };
  for (const entry of [['DELETE', '/nodes/topic'], ['POST', '/nodes/topic/restore']] as const) expect(findAct(entry[0], entry[1])?.changes).toContainEqual(shortcuts);
  const held = new Map([[thread.id, thread]]);
  expect(treeChanges(held, [{ ...thread, deleted: true, tree_seq: 9 }])).toContainEqual(shortcuts);
  expect(treeChanges(new Map([[thread.id, { ...thread, deleted: true }]]), [{ ...thread, tree_seq: 10 }])).toContainEqual(shortcuts);
  // A rename is not a reason to read them: the tree names a shortcut's target at once.
  expect(treeChanges(held, [{ ...thread, name: 'Renamed', tree_seq: 11 }])).not.toContainEqual(shortcuts);
});

it('asks the lists of shortcuts how a target stands when its row leaves a page of the live tree with no word of why, only where one opens it', () => {
  const shortcuts = { missing: [{ key: ['shortcuts'] }, { key: ['favorites'], exact: true }, { key: ['names'] }], allObserved: true, cancelPending: true };
  const held = new Map([[thread.id, thread]]);
  // Moved, deleted on another device, or no longer the reader's: the page of the topic no longer has the thread.
  expect(treeChanges(held, [], [thread.id])).not.toContainEqual(shortcuts);
  const kept: Shortcut = { id: 'kept', node_id: 'project', target: { kind: 'thread', id: thread.id }, position: '1', state: 'open',
    item: { name: 'Release notes', path: [], org_id: 'org', archived: false, color: null }, org_id: null, view: null };
  queryClient.setQueryData(['shortcuts', 'project'], { pages: [{ items: [kept], next_cursor: null }], pageParams: [null] });
  expect(treeChanges(held, [], [thread.id])).toContainEqual(shortcuts);
  expect(treeChanges(held, [], ['other'])).not.toContainEqual(shortcuts);
  // One the reader's own deletion already said is not asked about again.
  sayDeleted(queryClient, new Set([thread.id]));
  expect(treeChanges(held, [], [thread.id])).not.toContainEqual(shortcuts);
  // Starred is a list of shortcuts too.
  queryClient.setQueryData(['favorites'], [{ ...kept, id: 'starred', node_id: null }]);
  expect(treeChanges(held, [], [thread.id])).toContainEqual(shortcuts);
});

for (const locale of ['en', 'zh-CN'] as const) {
  it(`says in the conversation that a place went to the Trash, not that it was archived (${locale})`, async () => {
    await setLocale(locale);
    const payload: MarkerPayload = { marker: 'deleted', data: { by: ADA, node: { id: 'topic', kind: 'topic', name: 'Release', redacted: false } } };
    const said = markerSentence(payload, i18n.t, { locale });
    expect(said).toBe(i18n.t('timeline.marker.deleted', { by: 'Ada', node: 'Release' }));
    expect(said).not.toBe(i18n.t('timeline.marker.archived', { by: 'Ada', node: 'Release' }));
    expect(said).toContain(locale === 'en' ? 'Trash' : '回收站');
  });

  it(`says in the Trash that a place comes back with what was in it (${locale})`, async () => {
    await setLocale(locale);
    const lead = i18n.t('trace.recentDeletedLead');
    expect(lead).not.toMatch(locale === 'en' ? /separately/u : /单独/u);
    expect(lead).toMatch(locale === 'en' ? /with everything that was in it/u : /随它一起回来/u);
  });
}
