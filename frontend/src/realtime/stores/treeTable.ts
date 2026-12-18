/** The rows of a tree by id, kept so that a change of a few rows does not copy the thousands that did not change.
 *
 * A table is never changed once it is made, as a map the store holds is never changed: a change makes a new one. Where a plain map is
 * copied whole for every change of one row (some hundred kilobytes of garbage for a tree of two thousand places, every time a thread
 * far away changes its state), a table holds the rows of the map it was made from as they were and, beside them, the rows that have
 * been put in since: a change copies those few. When they have grown past what a copy of them should cost (`room`), the table is folded
 * into a plain map once and the count starts again, so that a change costs the rows beside the base, which grow with the square root of
 * the rows, and the fold is paid by many changes.
 *
 * It answers as a map does, in the order a map would have, so that what reads the rows of a tree reads them as before. It only takes rows
 * in: a row that leaves is a write of its own kind, which copies the rows into a map (`RowTable.copy`).
 */
import type { TreeNode } from '@/generated/api-types';

export type Rows = ReadonlyMap<string, TreeNode>;

/**
 * How many rows may lie beside a base of this size before they are folded into it. A change copies the rows beside the base and a fold
 * copies the base, one for about every `room / d` changes when each puts in `d` rows that are not beside it yet: the cost of a change is
 * about `room / 2 + base * d / room`, least where `room` is some `sqrt(2 * base * d)`. Rows that change far away are a handful (the
 * thread and the places above it), so `d` is a few and the room is twice the root of the base, and never less than a screenful.
 */
function room(base: number): number {
  return Math.max(64, Math.ceil(2 * Math.sqrt(base)));
}

const NONE: ReadonlyMap<string, TreeNode> = new Map();

export class RowTable implements ReadonlyMap<string, TreeNode> {
  /** How many rows it holds: the base's, and those beside it that the base does not hold. */
  readonly size: number;
  /** The rows as a plain map holds them; shared by every table made from it, and never changed. */
  readonly base: Rows;
  /** The rows that replace the base's own, and those put in after it; never changed. */
  readonly beside: Rows;

  private constructor(base: Rows, beside: Rows, size: number) {
    this.base = base;
    this.beside = beside;
    this.size = size;
  }

  /**
   * The rows of `from` with `changes` put in: a row that `from` holds is replaced where it stands, any other comes last, as `Map.set` does.
   * `from` itself where nothing is put in.
   */
  static derive(from: Rows, changes: Rows): Rows {
    if (changes.size === 0) return from;
    const base = from instanceof RowTable ? from.base : from;
    const beside = new Map<string, TreeNode>();
    if (from instanceof RowTable) from.beside.forEach((row, id) => beside.set(id, row));
    let size = from.size;
    changes.forEach((row, id) => {
      if (!beside.has(id) && !base.has(id)) size += 1;
      beside.set(id, row);
    });
    if (beside.size > room(base.size)) return RowTable.fold(base, beside);
    return new RowTable(base, beside, size);
  }

  /** A plain map of the rows of `rows`, with `changes` put in as `derive` does, that a writer may change as it likes. */
  static copy(rows: Rows, changes: Rows | null = null): Map<string, TreeNode> {
    const copy = new Map<string, TreeNode>();
    rows.forEach((row, id) => copy.set(id, row));
    changes?.forEach((row, id) => copy.set(id, row));
    return copy;
  }

  private static fold(base: Rows, beside: Rows): Map<string, TreeNode> {
    const folded = new Map<string, TreeNode>();
    base.forEach((row, id) => folded.set(id, beside.get(id) ?? row));
    beside.forEach((row, id) => {
      if (!base.has(id)) folded.set(id, row);
    });
    return folded;
  }

  get(id: string): TreeNode | undefined {
    return this.beside.get(id) ?? this.base.get(id);
  }

  has(id: string): boolean {
    return this.beside.has(id) || this.base.has(id);
  }

  forEach(visit: (row: TreeNode, id: string, rows: Rows) => void, thisArg?: unknown): void {
    this.base.forEach((row, id) => visit.call(thisArg, this.beside.get(id) ?? row, id, this));
    this.beside.forEach((row, id) => {
      if (!this.base.has(id)) visit.call(thisArg, row, id, this);
    });
  }

  *entries(): Generator<[string, TreeNode], undefined, unknown> {
    for (const [id, row] of this.base) yield [id, this.beside.get(id) ?? row];
    for (const [id, row] of this.beside) if (!this.base.has(id)) yield [id, row];
    return undefined;
  }

  *keys(): Generator<string, undefined, unknown> {
    for (const id of this.base.keys()) yield id;
    for (const id of this.beside.keys()) if (!this.base.has(id)) yield id;
    return undefined;
  }

  *values(): Generator<TreeNode, undefined, unknown> {
    for (const [id, row] of this.base) yield this.beside.get(id) ?? row;
    for (const [id, row] of this.beside) if (!this.base.has(id)) yield row;
    return undefined;
  }

  [Symbol.iterator](): Generator<[string, TreeNode], undefined, unknown> {
    return this.entries();
  }
}

/**
 * The ids of the rows that differ between two states of a tree's rows: a row put in, taken out, or replaced by another object. Two tables
 * made from one base are told apart by the rows beside it alone, so that a change of a few rows asks about a few; any other two are
 * compared row by row.
 */
export function changedRows(before: Rows, after: Rows): string[] {
  const ids: string[] = [];
  if (before === after) return ids;
  const base = before instanceof RowTable ? before.base : before;
  if (base === (after instanceof RowTable ? after.base : after)) {
    const held = before instanceof RowTable ? before.beside : NONE, now = after instanceof RowTable ? after.beside : NONE;
    now.forEach((row, id) => {
      if (before.get(id) !== row) ids.push(id);
    });
    held.forEach((row, id) => {
      if (!now.has(id) && after.get(id) !== row) ids.push(id);
    });
    return ids;
  }
  after.forEach((row, id) => {
    if (before.get(id) !== row) ids.push(id);
  });
  before.forEach((_row, id) => {
    if (!after.has(id)) ids.push(id);
  });
  return ids;
}
