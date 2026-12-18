/** The rows of a tree as a table: a change of a few rows copies a few, and everything that reads the rows reads them as it read a map. */
import { expect, it } from 'vitest';
import type { TreeNode } from '@/generated/api-types';
import { changedRows, RowTable } from '@/realtime/stores/treeTable';
import { treeNode } from '../doubles/tree-node';

const row = (id: string, name = id): TreeNode => treeNode({ id, kind: 'topic', parent_id: 'project', name });
const mapOf = (count: number): Map<string, TreeNode> => new Map(Array.from({ length: count }, (_, at) => [`row-${at}`, row(`row-${at}`)]));
const changes = (...rows: TreeNode[]): ReadonlyMap<string, TreeNode> => new Map(rows.map((one) => [one.id, one]));
const entriesOf = (rows: ReadonlyMap<string, TreeNode>): [string, TreeNode][] => [...rows];

it('answers as the map it was made from would after the same writes: the same rows in the same order, a replaced row where it stood and a new one last', () => {
  const base = mapOf(300);
  const reference = new Map(base);
  let table: ReadonlyMap<string, TreeNode> = base;
  // Replaced rows, new rows, a row replaced again, a new row replaced: far more writes than one table holds beside its base, so it is folded on the way.
  for (let step = 0; step < 400; step += 1) {
    const id = step % 3 === 0 ? `new-${step}` : `row-${(step * 7) % 300}`;
    const one = row(id, `name ${step}`);
    reference.set(id, one);
    table = RowTable.derive(table, changes(one));
    expect(table.size).toBe(reference.size);
  }
  expect(entriesOf(table)).toEqual(entriesOf(reference));
  expect([...table.keys()]).toEqual([...reference.keys()]);
  expect([...table.values()]).toEqual([...reference.values()]);
  const visited: string[] = [];
  table.forEach((one, id, whole) => { expect(whole).toBe(table); visited.push(`${id}:${one.name}`); });
  expect(visited).toEqual([...reference].map(([id, one]) => `${id}:${one.name}`));
  for (const [id, one] of reference) {
    expect(table.get(id)).toBe(one);
    expect(table.has(id)).toBe(true);
  }
  expect(table.get('nowhere')).toBeUndefined();
  expect(table.has('nowhere')).toBe(false);
});

it('never changes a table it was made from, nor the map under it', () => {
  const base = mapOf(100);
  const first = RowTable.derive(base, changes(row('row-1', 'first'), row('added')));
  const second = RowTable.derive(first, changes(row('row-1', 'second'), row('row-2', 'second')));
  expect(base.get('row-1')?.name).toBe('row-1');
  expect(base.has('added')).toBe(false);
  expect(first.get('row-1')?.name).toBe('first');
  expect(first.get('row-2')?.name).toBe('row-2');
  expect(first.size).toBe(101);
  expect(second.get('row-1')?.name).toBe('second');
  expect(second.get('row-2')?.name).toBe('second');
  expect(second.size).toBe(101);
});

it('copies the rows that lie beside its base and not the base: a change of one row in a large tree puts in one', () => {
  const base = mapOf(5_000);
  let table: ReadonlyMap<string, TreeNode> = base;
  for (let step = 0; step < 40; step += 1) table = RowTable.derive(table, changes(row(`row-${step}`, `changed ${step}`)));
  expect(table).toBeInstanceOf(RowTable);
  const held = table as RowTable;
  // The rows of the map it was made from are the map's own, shared and not copied, and beside them are the forty that were put in.
  expect(held.base).toBe(base);
  expect(held.beside.size).toBe(40);
  // Rows beside the base never grow past a few times the root of what the base holds.
  for (let step = 40; step < 1_000; step += 1) {
    table = RowTable.derive(table, changes(row(`row-${step}`, `changed ${step}`)));
    if (table instanceof RowTable) expect(table.beside.size).toBeLessThanOrEqual(Math.ceil(2 * Math.sqrt(table.base.size)));
  }
  expect(table.size).toBe(5_000);
  expect(table.get('row-999')?.name).toBe('changed 999');
});

it('is the table it was where nothing is put in, and makes a plain map for a writer that takes rows out', () => {
  const base = mapOf(10);
  expect(RowTable.derive(base, new Map())).toBe(base);
  const table = RowTable.derive(base, changes(row('row-3', 'three'), row('last')));
  const copy = RowTable.copy(table);
  expect(copy).toBeInstanceOf(Map);
  expect(entriesOf(copy)).toEqual(entriesOf(table));
  copy.delete('row-0');
  expect(table.has('row-0')).toBe(true);
  expect([...RowTable.copy(base, changes(row('row-2', 'two'), row('end'))).keys()]).toEqual([...base.keys(), 'end']);
});

it('tells which rows differ: two tables of one base by the rows beside it, any two by comparing them', () => {
  const base = mapOf(2_000);
  const first = RowTable.derive(base, changes(row('row-1', 'one'), row('row-2', 'two')));
  const second = RowTable.derive(first, changes(row('row-2', 'two again'), row('row-9', 'nine'), row('added')));
  expect(changedRows(first, first)).toEqual([]);
  expect(changedRows(base, first).sort()).toEqual(['row-1', 'row-2']);
  expect(changedRows(first, base).sort()).toEqual(['row-1', 'row-2']);
  expect(changedRows(first, second).sort()).toEqual(['added', 'row-2', 'row-9']);
  expect(changedRows(second, first).sort()).toEqual(['added', 'row-2', 'row-9']);
  // A row whose object is replaced by an equal one is another object, and told.
  expect(changedRows(base, RowTable.derive(base, changes({ ...base.get('row-5')! }))).sort()).toEqual(['row-5']);
  // Tables of other bases, and plain maps.
  const other = new Map(base);
  other.delete('row-7');
  other.set('row-1', base.get('row-1')!);
  expect(changedRows(base, other)).toEqual(['row-7']);
  expect(changedRows(other, base)).toEqual(['row-7']);
  expect(changedRows(first, other).sort()).toEqual(['row-1', 'row-2', 'row-7']);
  expect(changedRows(new Map(), first)).toHaveLength(2_000);
});
