/** Screens that count or list what lies below a place read it from the server, not from the branches the left bar has open. */
import { cleanup, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { client } from '@/api/client';
import { hierarchyFeed } from '@/api/hierarchyFeed';
import { AttentionChips } from '@/features/org/ProjectCards';
import { ProjectActivity } from '@/features/project/Activity';
import { atLeast } from '@/features/navigation/places';
import { i18n } from '@/i18n';
import { treeWriter, useTreeStore } from '@/realtime/stores/tree';
import type { OrgTreeGetReply } from '@/generated/api-types';
import { listedTreeNode } from '../doubles/tree-node';
import { show } from './support';

interface Reply { data: OrgTreeGetReply; response: Response }
const calls = vi.hoisted(() => ({ get: vi.fn<(path: string, init: { params: { query: Record<string, unknown> } }) => Promise<Reply>>() }));
vi.mock('@/api/client', async (load) => ({ ...await load<object>(), api: { GET: calls.get } }));
vi.mock('@/features/workbench/KeptQueries', async (load) => ({ ...await load<object>(), useViewReadsReady: () => true }));
vi.mock('@/features/org/Activity', () => ({ ActivityFeed: () => null }));

const initial = client.session.getState();
const root = listedTreeNode({ id: 'root', kind: 'org', parent_id: null });
const web = listedTreeNode({ id: 'web', kind: 'project', parent_id: 'root', name: 'Web' });
const folder = (id: string) => listedTreeNode({ id, kind: 'project', parent_id: 'web', name: id });

/** The folders of the project, `pages` pages of one; with `endless`, a next page always follows. */
function folders(pages: number, endless = false): (path: string, init: { params: { query: Record<string, unknown> } }) => Promise<Reply> {
  return (_path, init) => {
    const cursor = init.params.query.cursor;
    const at = typeof cursor === 'string' ? Number(cursor.slice(1)) : 0;
    const more = endless || at + 1 < pages;
    return Promise.resolve({
      data: { seq: 1, since: null, complete: !more, feed: hierarchyFeed(), page_size: 1, ancestors: [root, web], nodes: [folder(`folder-${at}`)], next_cursor: more ? `c${at + 1}` : null },
      response: new Response(null, { status: 200 }),
    });
  };
}

beforeEach(() => {
  calls.get.mockReset();
  client.session.setState({ status: 'signed_in', userId: 'person', readerVersion: (client.session.getState().readerVersion ?? 0) + 1 });
  // The left bar holds the root branch only: nothing of the project's folders.
  treeWriter.branch('root', 'root', [web], 1, [], [root]);
});
afterEach(() => { cleanup(); treeWriter.clear(); client.session.setState(initial); });

it('counts the folders of a project from its own read while the held tree has none of them', async () => {
  expect(useTreeStore.getState().byOrg.get('root')?.nodes.has('folder-0')).toBe(false);
  calls.get.mockImplementation(folders(3));
  show(<ProjectActivity projectId="web" name="Web" orgId="root" />);
  expect(await screen.findByText(i18n.t('folders.takesIn', { name: 'Web', count: 3 }))).toBeVisible();
  expect(calls.get.mock.calls[0]?.[1].params.query).toMatchObject({ below_id: 'web', kind: 'project' });
});

it('says no count where the pages read stop before the end', async () => {
  calls.get.mockImplementation(folders(1, true));
  show(<ProjectActivity projectId="web" name="Web" orgId="root" />);
  await waitFor(() => expect(calls.get).toHaveBeenCalledTimes(10));
  await new Promise((resolve) => setTimeout(resolve, 30));
  expect(screen.queryByText(/folders? in it/)).not.toBeInTheDocument();
});

it('says a count as a lower bound with a plus after its number', () => {
  expect(atLeast('3 running', true)).toBe('3+ running');
  expect(atLeast('3 running', false)).toBe('3 running');
  show(<AttentionChips stats={{ running: 2, waiting: 0, approvals: 0, blocked: 0 }} partial />);
  expect(screen.getByText('2+ running')).toBeVisible();
});
