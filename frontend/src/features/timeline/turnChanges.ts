/** A turn's reported edits and observed end coverage, independent of their display. */
import type { TFunction } from 'i18next';
import { isOrchOwn } from '@/features/inspector/orchOwn';
import { recordedLimitWords } from '@/features/source/recordedLimit';
import type { FileChange, Item, Turn } from '@/generated/api-types';

export interface TurnChanges {
  files: { change: FileChange | { path: string; change: null; old_path?: string | null }; itemId: string | null }[];
  added: number;
  removed: number;
  partial: boolean;
  coverage: 'observed' | 'scoped' | 'tools';
  reported: number;
  /** Nothing is known of what the turn changed and its end was observed as not whole: its changes were not recorded, which is not the same as none. */
  unrecorded: boolean;
}

function snapshotChanges(item: Item): FileChange[] | null {
  if (item.kind !== 'marker' || item.payload.marker !== 'harness_changed' || item.payload.data.change !== 'turn_diff') return null;
  const value = item.payload.data.value;
  if (typeof value !== 'object' || value === null || !('changes' in value) || !Array.isArray(value.changes)) return null;
  const changes: FileChange[] = [];
  const reported: unknown[] = value.changes;
  for (const raw of reported) {
    if (typeof raw !== 'object' || raw === null) return null;
    const row = raw as Record<string, unknown>;
    const { path, change, old_path, diff, added, removed, binary, truncated } = row;
    if (typeof path !== 'string' || (change !== 'add' && change !== 'modify' && change !== 'delete' && change !== 'rename')
      || !(old_path === null || typeof old_path === 'string') || !(diff === null || typeof diff === 'string')
      || typeof added !== 'number' || !Number.isFinite(added) || typeof removed !== 'number' || !Number.isFinite(removed)
      || typeof binary !== 'boolean' || typeof truncated !== 'boolean') return null;
    // Keep only the public diff fields; a summary is no substitute for a tool's retained restore images.
    changes.push({ path, change, old_path, diff, added, removed, binary, truncated });
  }
  return changes;
}

/** A native turn/stream snapshot replaces its component edits, including an empty net change. */
export function turnChanges(items: ReadonlyMap<string, Item>, order: readonly string[], turnId: string,
  { stream, observed, complete = true, lines }: { stream?: string; observed?: readonly string[] | null | undefined; complete?: boolean; lines?: { added: number; removed: number } | undefined } = {}): TurnChanges {
  const paths = new Map<string, TurnChanges['files'][number]>();
  const snapshots = new Map<string, FileChange[]>();
  const streams = new Set<string>();
  const scope = (item: Item) => JSON.stringify([item.segment_id, item.stream]);
  const candidates = new Map<string, Item>();
  const reported = new Set<string>();
  for (const item of items.values()) {
    if (item.turn_id !== turnId || (stream !== undefined && item.stream !== stream)) continue;
    if (item.kind === 'tool_call' && item.payload.tool.kind === 'file_change') {
      for (const change of item.payload.tool.changes) if (!isOrchOwn(change.path)) reported.add(change.path);
    } else {
      const changes = snapshotChanges(item);
      if (changes === null) continue;
      snapshots.set(item.id, changes);
      streams.add(scope(item));
      for (const change of changes) if (!isOrchOwn(change.path)) reported.add(change.path);
    }
    candidates.set(item.id, item);
  }
  // Preserve conversation order for edits with equal timestamps and sequence numbers.
  // A held edit outside that order still counts after the ordered ones.
  const held: Item[] = [];
  if (candidates.size > 1) {
    for (const id of order) {
      const item = candidates.get(id);
      if (item === undefined) continue;
      held.push(item);
      candidates.delete(id);
      if (candidates.size === 0) break;
    }
  }
  for (const item of candidates.values()) held.push(item);
  held.sort((a, b) => Date.parse(a.updated_at) - Date.parse(b.updated_at) || a.seq_updated - b.seq_updated);
  const netMain = [...snapshots.keys()].some((id) => items.get(id)?.stream === 'main');
  let added = 0; let removed = 0;
  // The product's own files are no change of the thread's; their lines are taken from what the server wrote of the turn's.
  let ownAdded = 0; let ownRemoved = 0;
  const net = new Map<string, FileChange>();
  for (const item of held) {
    const snapshot = snapshots.get(item.id);
    // The turn's native net diff of the main stream already holds what the turn's other streams wrote: their own edits are not added to it.
    const edits = item.kind === 'tool_call' && item.payload.tool.kind === 'file_change' && !streams.has(scope(item)) && !(netMain && item.stream !== 'main') ? item.payload.tool.changes : [];
    for (const change of snapshot ?? edits) {
      if (isOrchOwn(change.path)) { ownAdded += change.added; ownRemoved += change.removed; continue; }
      paths.set(change.path, { change, itemId: item.id });
      if (snapshot === undefined) { added += change.added; removed += change.removed; }
      else net.set(change.path, change);
    }
  }
  for (const change of net.values()) { added += change.added; removed += change.removed; }
  const seen = observed === undefined || observed === null ? observed : observed.filter((path) => !isOrchOwn(path));
  const known = seen !== undefined && seen !== null;
  const files = known ? [...new Set(complete ? seen : [...seen, ...paths.keys()])].map((path) => paths.get(path) ?? { change: { path, change: null }, itemId: null }) : [...paths.values()];
  // The server wrote the turn's own totals at its end: they are the turn's, whatever part of its rows this page holds.
  if (lines !== undefined && stream === undefined && known) { added = Math.max(0, lines.added - ownAdded); removed = Math.max(0, lines.removed - ownRemoved); }
  return { files, added, removed, reported: reported.size, coverage: known ? (complete ? 'observed' : 'scoped') : 'tools', partial: !known || !complete || files.some((file) => file.itemId === null), unrecorded: !complete && files.length === 0 };
}

/** What the server observed of a turn at its end: the changed paths (absent where it did not observe) and whether they are whole. */
export function observationOf(turn: Pick<Turn, 'files_changed_paths' | 'files_changed_complete'> & Partial<Pick<Turn, 'files_added' | 'files_removed'>> | undefined): { observed: readonly string[] | null | undefined; complete: boolean; lines: { added: number; removed: number } | undefined } {
  const lines = turn?.files_added === undefined || turn.files_added === null || turn.files_removed === undefined || turn.files_removed === null ? undefined : { added: turn.files_added, removed: turn.files_removed };
  return { observed: turn?.files_changed_paths, complete: turn?.files_changed_complete !== false, lines };
}

/** The words of a turn's count, the same on every screen: the observed number, the known one where the recording is not whole, or what file tools reported. */
export function filesCountLabel(t: TFunction, coverage: TurnChanges['coverage'], count: number): string {
  return t(coverage === 'observed' ? 'thread.turnFiles.changed' : coverage === 'scoped' ? 'thread.turnFiles.known' : 'thread.turnFiles.reported', { count });
}

export function turnFilesLabel(t: TFunction, changes: Pick<TurnChanges, 'coverage' | 'files'>): string {
  return filesCountLabel(t, changes.coverage, changes.files.length);
}

/** The same count in the short form of the work line, which stands among other counts. */
export function workFilesLabel(t: TFunction, coverage: TurnChanges['coverage'], count: number): string {
  return t(coverage === 'observed' ? 'timeline.group.changed' : coverage === 'scoped' ? 'timeline.group.known' : 'timeline.group.reported', { count });
}

/** Why a count is not the observed one, for its tooltip: the reason the whole recording is missing, where the server named one. */
export function partialReason(t: TFunction, notice: string | null | undefined): string {
  return `${t('largeTree.recordingFileTools')} · ${noticeWords(t, notice)}`;
}

/** The reason a whole recording is missing, in a few words; where the server named none, that no whole recording was made. */
export function noticeWords(t: TFunction, notice: string | null | undefined): string {
  return recordedLimitWords(t, notice) ?? (notice === 'too_large' ? t('largeTree.recordingTooLarge') : notice === 'live_tree' ? t('largeTree.recordingLive')
    : notice === 'off' || notice === 'timeout' || notice === 'not_ready' || notice === 'store_unavailable' || notice === 'folder_missing' ? t(`thread.turnFiles.reasons.${notice}`)
      : notice === 'indexing' ? t('thread.turnFiles.reasons.not_ready') : t('thread.turnFiles.reasons.unobserved'));
}

/** Whether any of these turns has changes nobody recorded: its end was observed as not whole and not one file is known of it. */
export function anyUnrecorded(turns: Iterable<Pick<Turn, 'files_changed_paths' | 'files_changed_complete'>>): boolean {
  for (const turn of turns) if (turn.files_changed_complete === false && (turn.files_changed_paths ?? []).length === 0) return true;
  return false;
}

/** The first reason a thread's turns name for a missing recording; a turn after the first affected one does not repeat it. */
export function recordingNoticeOf(turns: Iterable<Pick<Turn, 'recording_notice'>>): string | null {
  for (const turn of turns) if (turn.recording_notice !== null && turn.recording_notice !== undefined) return turn.recording_notice;
  return null;
}

/** How a set of turns' observations cover them together: all whole is observed, none is the tools', anything between is known only in part. */
export function scopeCoverage(turns: Iterable<Pick<Turn, 'files_changed_paths' | 'files_changed_complete'>>): TurnChanges['coverage'] {
  let observed = 0, missing = 0, partial = false;
  for (const turn of turns) {
    if (turn.files_changed_paths === null || turn.files_changed_paths === undefined) missing += 1;
    else { observed += 1; if (turn.files_changed_complete === false) partial = true; }
  }
  return observed === 0 && missing > 0 ? 'tools' : missing > 0 || partial ? 'scoped' : 'observed';
}
