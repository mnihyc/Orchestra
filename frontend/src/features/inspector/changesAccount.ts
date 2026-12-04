/** What a scope's turns changed, one row for each path: the figures of its turn or thread and not those of its last edit.
 *
 * A path the tools reported has its edits, in order, and the sum of what they added and removed. A path only the turns
 * observed (a file a command wrote) has no edit and no difference: it is a row that says so and opens the file as it is.
 */
import type { EnvironmentChange, FileChange } from '@/generated/api-types';
import { hunksOf } from '@/features/source/words';

export interface AccountRow {
  path: string;
  /** Every entry the tools reported for the path, oldest first. */
  entries: EnvironmentChange[];
  /** The entries that are edits: one with no hunks, and no structural change, is not. */
  edits: EnvironmentChange[];
  added: number;
  removed: number;
  /** Its last entry, which the row's acts (open the difference, undo) are on; null for a file only a command wrote. */
  latest: EnvironmentChange | null;
  byCommand: boolean;
}

/** Orch keeps its own files in the workspace under `.orch`: what the workspace shows changed there is Orch's, not the agent's work. */
const ORCH_OWN = /^(?:\.\/)?\.orch(?:\/|$)/;

/** An entry is an edit when it changed lines, a binary, or the file's existence or name; an empty modification is not. */
export function isEdit(change: FileChange): boolean {
  if (change.binary || change.change !== 'modify' || change.added > 0 || change.removed > 0) return true;
  return change.diff !== null && hunksOf(change.diff).length > 0;
}

export function accountRows(changes: readonly EnvironmentChange[], observed: readonly string[]): AccountRow[] {
  const byPath = new Map<string, EnvironmentChange[]>();
  for (const entry of changes) byPath.set(entry.path, [...byPath.get(entry.path) ?? [], entry]);
  const reported: AccountRow[] = [...byPath].map(([path, entries]) => {
    const edits = entries.filter(isEdit);
    return { path, entries, edits, added: edits.reduce((sum, entry) => sum + entry.added, 0), removed: edits.reduce((sum, entry) => sum + entry.removed, 0),
      latest: entries.at(-1) ?? null, byCommand: false };
  });
  reported.sort((one, other) => Date.parse(other.latest?.at ?? '') - Date.parse(one.latest?.at ?? ''));
  const commands: AccountRow[] = [...new Set(observed)].filter((path) => !byPath.has(path) && !ORCH_OWN.test(path)).sort()
    .map((path) => ({ path, entries: [], edits: [], added: 0, removed: 0, latest: null, byCommand: true }));
  return [...reported, ...commands];
}

/** The figures of a scope: distinct files, and the lines its edits added and removed. */
export function accountTotals(rows: readonly AccountRow[]): { files: number; added: number; removed: number } {
  return { files: rows.length, added: rows.reduce((sum, row) => sum + row.added, 0), removed: rows.reduce((sum, row) => sum + row.removed, 0) };
}
