/** A row's reader is drawn again for a change of its own row alone, however many rows the tree holds. */
import { act, cleanup, render } from '@testing-library/react';
import { afterEach, expect, it } from 'vitest';
import type { TreeNode } from '@/generated/api-types';
import { treeWriter, useOrgStructure, useTreeNode } from '@/realtime/stores/tree';
import { treeNode } from '../doubles/tree-node';

const root = treeNode({ id: 'org', kind: 'org', parent_id: null });
const many = Array.from({ length: 50 }, (_, at) => treeNode({ id: `p${at}`, kind: 'project', parent_id: 'org', name: `P${at}` }));
const draws = new Map<string, number>();

function Reader({ id }: { id: string }) {
  const node = useTreeNode(id);
  draws.set(id, (draws.get(id) ?? 0) + 1);
  return <span data-testid={id}>{node?.name ?? '-'}</span>;
}

afterEach(() => {
  cleanup();
  treeWriter.clear();
  draws.clear();
});

it('only the reader of a changed row is drawn again', () => {
  act(() => treeWriter.branch('org', 'org', many, 1, [], [root]));
  const view = render(<>{many.map((row) => <Reader key={row.id} id={row.id} />)}</>);
  expect([...draws.values()].every((count) => count === 1)).toBe(true);
  act(() => treeWriter.branch('org', 'org', many.map((row) => (row.id === 'p7' ? { ...row, name: 'Renamed', tree_seq: 2 } : row)), 2, [], [root]));
  expect(view.getByTestId('p7').textContent).toBe('Renamed');
  expect(draws.get('p7')).toBe(2);
  expect([...draws].filter(([id]) => id !== 'p7').every(([, count]) => count === 1)).toBe(true);
});

it('a row that is deleted reads as none, and one that goes away with its tree too', () => {
  act(() => treeWriter.branch('org', 'org', many, 1, [], [root]));
  const view = render(<Reader id="p3" />);
  act(() => treeWriter.branch('org', 'org', many.map((row) => (row.id === 'p3' ? { ...row, deleted: true, tree_seq: 2 } : row)), 2, [], [root]));
  expect(view.getByTestId('p3').textContent).toBe('-');
  act(() => treeWriter.evict('org'));
  expect(view.getByTestId('p3').textContent).toBe('-');
});

function Structure({ orgId, live = false }: { orgId: string; live?: boolean }) {
  const tree = useOrgStructure(orgId, live);
  draws.set(`structure${live ? '-live' : ''}`, (draws.get(`structure${live ? '-live' : ''}`) ?? 0) + 1);
  return <span>{tree.nodes.get('p1')?.thread?.state ?? tree.nodes.size}</span>;
}

it('the structure is drawn again for a change of structure, and a live reader for any change of a row', () => {
  const withThread = (state: 'idle' | 'running', seq: number): TreeNode => ({ ...many[1]!, tree_seq: seq, folded: { has_children: true, waiting: 0, unread: false, mentions: 0, urgency: state === 'idle' ? null : 'running' } });
  act(() => treeWriter.branch('org', 'org', [many[0]!, withThread('idle', 1)], 1, [], [root]));
  render(<><Structure orgId="org" /><Structure orgId="org" live /></>);
  act(() => treeWriter.branch('org', 'org', [many[0]!, withThread('running', 2)], 2, [], [root]));
  expect(draws.get('structure')).toBe(1);
  expect(draws.get('structure-live')).toBe(2);
  act(() => treeWriter.branch('org', 'org', [many[0]!, { ...withThread('running', 3), name: 'New name' }], 3, [], [root]));
  expect(draws.get('structure')).toBe(2);
});
