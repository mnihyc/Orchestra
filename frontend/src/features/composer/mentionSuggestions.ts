/** What the file picker offers before anything is typed: the files this thread changed, newest first, then the files opened in tabs,
 * most recent first. Both are held by the page already; the product's own files are neither. */
import { isOrchOwn } from '@/features/inspector/orchOwn';
import type { Item } from '@/generated/api-types';

export interface SuggestedFile {
  path: string;
  why: 'changed' | 'opened';
}

export function suggestedFiles(items: Iterable<Item>, opened: readonly string[]): SuggestedFile[] {
  const changed: { path: string; at: number; seq: number }[] = [];
  for (const item of items) {
    if (item.kind !== 'tool_call' || item.payload.tool.kind !== 'file_change') continue;
    const at = Date.parse(item.updated_at);
    for (const change of item.payload.tool.changes) if (change.change !== 'delete') changed.push({ path: change.path, at: Number.isNaN(at) ? 0 : at, seq: item.seq_updated });
  }
  // Newest first; rows made in the same moment by the later of them.
  changed.sort((one, other) => other.at - one.at || other.seq - one.seq);
  const seen = new Set<string>();
  const rows: SuggestedFile[] = [];
  for (const [path, why] of [...changed.map((entry) => [entry.path, 'changed'] as const), ...opened.map((path) => [path, 'opened'] as const)]) {
    if (isOrchOwn(path) || seen.has(path)) continue;
    seen.add(path);
    rows.push({ path, why });
  }
  return rows;
}
