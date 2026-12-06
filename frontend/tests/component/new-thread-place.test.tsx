/** "New thread here" has a place where the person has places but none remembered: the newest topic, else the newest project, of their home. */
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { useNewThreadPlace } from '@/features/resources/machines/useNewThreadPlace';
import type { Node, TreeNode } from '@/generated/api-types';

const world = vi.hoisted(() => ({ remembered: null as string | null, nodes: new Map<string, unknown>(), tree: [] as unknown[] }));
vi.mock('@/features/navigation/lastPlace', () => ({ devicePlace: () => world.remembered === null ? null : { node_id: world.remembered, route: '/x' } }));
vi.mock('@/realtime/stores/tree', async (load) => ({ ...await load<object>(), useOrgTree: () => ({ nodes: new Map() }) }));
vi.mock('@/api/nodes', async (load) => ({
  ...await load<object>(),
  nodeQuery: (id: string) => ({ queryKey: ['node', id], queryFn: () => Promise.resolve(world.nodes.get(id)) }),
  fetchTreePage: (_home: string, selection: { kind: string }) => Promise.resolve({ nodes: world.tree.filter((row) => (row as TreeNode).kind === selection.kind) }),
}));

const ALLOWED = { permissions: ['project.create_topics', 'topic.start_threads'], administers: false, through: [], admin_only: [], participating: true };
const node = (id: string, kind: 'topic' | 'project', allowed = true) => ({ id, kind, name: id, archived: false, deleted: false, access: allowed ? ALLOWED : { ...ALLOWED, permissions: [] }, parent_id: 'home', path: [] });

function Probe() {
  const place = useNewThreadPlace(true, 'home');
  return <p role="status">{place === null ? 'none' : `${place.kind}:${place.id}`}</p>;
}
const view = (children: ReactNode) => render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>{children}</QueryClientProvider>);
const setWorld = (rows: ReturnType<typeof node>[], remembered: string | null = null) => {
  world.remembered = remembered;
  world.tree = rows;
  world.nodes = new Map(rows.map((row) => [row.id, row as unknown as Node]));
};
beforeEach(() => { world.remembered = null; world.nodes = new Map(); world.tree = []; });
afterEach(cleanup);

it('takes the newest topic of the home where no place is remembered', async () => {
  setWorld([node('t-1', 'topic'), node('t-3', 'topic'), node('t-2', 'topic'), node('p-9', 'project')]);
  view(<Probe />);
  await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('topic:t-3'));
});

it('takes the newest project where the home has no topic, and skips a place the person may not start a thread in', async () => {
  setWorld([node('p-1', 'project'), node('p-2', 'project', false)]);
  view(<Probe />);
  await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('project:p-1'));
});

it('has no place where the home has no project at all, and keeps the remembered place first', async () => {
  setWorld([]);
  view(<Probe />);
  await new Promise((done) => { setTimeout(done, 100); });
  expect(screen.getByRole('status')).toHaveTextContent('none');
  cleanup();
  setWorld([node('t-1', 'topic'), node('t-3', 'topic')], 't-1');
  view(<Probe />);
  await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('topic:t-1'));
});
