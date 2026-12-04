/** What lies below a place is one shared watch per place, kind and order: further pages up to a bound, rows gone with the last user. */
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { hierarchyFeed } from '@/api/hierarchyFeed';
import { client } from '@/api/client';
import { treeBelowKey, useTreeBelow } from '@/realtime/live';
import { treeWriter, useTreeStore } from '@/realtime/stores/tree';
import type { OrgTreeGetReply } from '@/generated/api-types';
import { listedTreeNode } from '../doubles/tree-node';

interface Reply { data: OrgTreeGetReply; response: Response }
const calls = vi.hoisted(() => ({ get: vi.fn<(path: string, init: { params: { query: Record<string, unknown> } }) => Promise<Reply>>() }));
vi.mock('@/api/client', async (load) => ({ ...await load<object>(), api: { GET: calls.get } }));
vi.mock('@/features/workbench/KeptQueries', async (load) => ({ ...await load<object>(), useViewReadsReady: () => true }));

const initial = client.session.getState();
const root = listedTreeNode({ id: 'root', kind: 'org', parent_id: null });
const project = listedTreeNode({ id: 'project', kind: 'project', parent_id: 'root' });
const thread = (id: string) => listedTreeNode({ id, kind: 'thread', parent_id: 'project' });
/** A tree of `pages` pages, one thread each; the last page has no cursor. */
function pagesOf(pages: number): (path: string, init: { params: { query: Record<string, unknown> } }) => Promise<Reply> {
  return (_path, init) => {
    const cursor = init.params.query.cursor;
    const at = typeof cursor === 'string' ? Number(cursor.slice(1)) : 0;
    return Promise.resolve({
      data: { seq: 1, since: null, complete: at + 1 >= pages, feed: hierarchyFeed(), page_size: 1, ancestors: [root, project], nodes: [thread(`t${at}`)],
        next_cursor: at + 1 < pages ? `c${at + 1}` : null },
      response: new Response(null, { status: 200 }),
    });
  };
}
const held = () => useTreeStore.getState().byOrg.get('root');
beforeEach(() => {
  calls.get.mockReset();
  client.session.setState({ status: 'signed_in', userId: 'person', readerVersion: (client.session.getState().readerVersion ?? 0) + 1 });
});
afterEach(() => { cleanup(); treeWriter.clear(); client.session.setState(initial); });

it('reads the pages below a place by itself, with the selection the server takes, and says when it has them all', async () => {
  calls.get.mockImplementation(pagesOf(3));
  const view = renderHook(() => useTreeBelow('root', 'project', { kind: 'thread', sort: 'changed', limit: 1 }));
  await vi.waitFor(() => expect(view.result.current.complete).toBe(true));
  expect(view.result.current).toEqual({ loaded: true, complete: true, error: null });
  expect(calls.get).toHaveBeenCalledTimes(3);
  expect(calls.get.mock.calls[0]?.[1].params.query).toMatchObject({ below_id: 'project', kind: 'thread', sort: 'changed', limit: 1 });
  expect(calls.get.mock.calls[0]?.[1].params.query).not.toHaveProperty('pages');
  expect(calls.get.mock.calls[0]?.[1].params.query).not.toHaveProperty('parent_id');
  expect(held()?.branches?.has('below:project:thread:changed')).toBe(true);
  expect(['t0', 't1', 't2'].every((id) => held()?.nodes.has(id))).toBe(true);
});

it('stops at the page bound and says the tree is not whole', async () => {
  calls.get.mockImplementation(pagesOf(5));
  const view = renderHook(() => useTreeBelow('root', 'project', { pages: 2 }));
  await vi.waitFor(() => expect(calls.get).toHaveBeenCalledTimes(2));
  await act(async () => { await new Promise((resolve) => setTimeout(resolve, 20)); });
  expect(calls.get).toHaveBeenCalledTimes(2);
  expect(view.result.current).toMatchObject({ loaded: true, complete: false });
});

it('shares one watch between two users of a key, and lets the rows go with the last one', async () => {
  calls.get.mockImplementation(pagesOf(1));
  const first = renderHook(() => useTreeBelow('root', 'project'));
  const second = renderHook(() => useTreeBelow('root', 'project'));
  await vi.waitFor(() => expect(second.result.current.complete).toBe(true));
  expect(calls.get).toHaveBeenCalledTimes(1);
  first.unmount();
  expect(held()?.branches?.has(treeBelowKey('project'))).toBe(true);
  second.unmount();
  expect(held()?.branches?.has(treeBelowKey('project'))).toBe(false);
  expect(held()?.nodes.has('t0')).toBe(false);
});

it('asks each page once however many views share the watch, so that the bound is counted in pages', async () => {
  calls.get.mockImplementation(pagesOf(8));
  const first = renderHook(() => useTreeBelow('root', 'project'));
  const second = renderHook(() => useTreeBelow('root', 'project'));
  await vi.waitFor(() => expect(second.result.current.complete).toBe(true));
  expect(first.result.current.complete).toBe(true);
  expect(calls.get).toHaveBeenCalledTimes(8);
  first.unmount(); second.unmount();
});

it('watches nothing without an org and a place', () => {
  const view = renderHook(() => useTreeBelow(null, 'project'));
  expect(view.result.current).toEqual({ loaded: false, complete: false, error: null });
  expect(calls.get).not.toHaveBeenCalled();
});
